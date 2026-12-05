//! The one place that names the TLS provider and builds the key-exchange
//! group list and the cipher-suite list of every SC configuration (#2871).
//!
//! Everything here is the TLS library's own: its provider, its group and
//! suite statics, its FIPS predicates. This module chooses which of them go
//! into the provider's public lists, and in which order; it does no
//! cryptography. The lists are spelled out rather than taken from the
//! library's defaults because those defaults change with the features any
//! crate in the build turns on (`prefer-post-quantum`, `tls12`, `fips`).
//!
//! On a rustls or aws-lc upgrade (last checked: rustls 0.23.47, aws-lc-rs
//! 1.19.0), recheck that `kx_group` still exports both hybrids, that a
//! client still sends its key share for the first listed group, and that
//! the FIPS guard below is still needed (see [`fips_guard`]).

use rustls::crypto::aws_lc_rs::{self as aws, cipher_suite as suite, kx_group as kx};
use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::{CommonState, SupportedCipherSuite};

use super::ScTlsConfigError;
use crate::sc::{
    ScAuthenticationPolicy, ScKeyExchangeFailure, ScKeyExchangeGroup as Group,
    ScKeyExchangePolicy as Policy,
};

/// Every group an SC connection may use, in offer order: the library's
/// static beside this stack's name for it. Policies only filter the list.
fn sc_groups() -> [(Group, &'static dyn SupportedKxGroup); 5] {
    [
        (Group::X25519Mlkem768, kx::X25519MLKEM768),
        (Group::Secp256r1Mlkem768, kx::SECP256R1MLKEM768),
        (Group::X25519, kx::X25519),
        (Group::Secp256r1, kx::SECP256R1),
        (Group::Secp384r1, kx::SECP384R1),
    ]
}

/// The TLS 1.3 suites, in the library's own default order; no TLS 1.2 suite,
/// whatever features the build has on.
fn sc_suites() -> [SupportedCipherSuite; 3] {
    [
        suite::TLS13_AES_256_GCM_SHA384,
        suite::TLS13_AES_128_GCM_SHA256,
        suite::TLS13_CHACHA20_POLY1305_SHA256,
    ]
}

/// The built-in aws-lc provider with the library's default lists. Fixed, so
/// that a caller's or a process-wide provider can't weaken the certificate
/// and key checks. Callers that negotiate use [`provider`]; this one is for
/// loading and comparing keys.
pub(crate) fn base() -> CryptoProvider {
    aws::default_provider()
}

/// The groups and suites of `policy`. With `fips`, only those the library
/// itself calls FIPS-approved stay, as its own default lists are filtered in
/// a FIPS build.
fn lists(
    policy: Policy,
    fips: bool,
) -> (
    Vec<&'static dyn SupportedKxGroup>,
    Vec<SupportedCipherSuite>,
) {
    let groups = sc_groups()
        .into_iter()
        .filter(|(group, _)| policy.permits(*group))
        .map(|(_, group)| group)
        .filter(|group| !fips || group.fips())
        .collect();
    let suites = sc_suites()
        .into_iter()
        .filter(|suite| !fips || suite.fips())
        .collect();
    (groups, suites)
}

/// The provider an SC configuration under `policy` and `authentication` is
/// built with: the built-in one with its two negotiation lists replaced,
/// and its signature verification list as the authentication policy has it
/// (#2872): the library's default list, or that list's ML-DSA-65 and
/// ML-DSA-87 entries alone. The key loader and the random source are the
/// library's defaults, untouched.
///
/// Every rustls configuration of this stack takes its provider from here,
/// and its verifiers are built on the same provider, so the schemes a
/// configuration offers and the algorithms it verifies with cannot differ.
pub(crate) fn provider(policy: Policy, authentication: ScAuthenticationPolicy) -> CryptoProvider {
    let base = base();
    // The library's own run-time signal for a FIPS-mode module.
    let fips = base.secure_random.fips();
    let (kx_groups, cipher_suites) = lists(policy, fips);
    CryptoProvider {
        kx_groups,
        cipher_suites,
        signature_verification_algorithms: super::authentication::verification(
            base.signature_verification_algorithms,
            authentication,
        ),
        ..base
    }
}

/// Whether `policy` leaves any group to negotiate with in this build. A
/// FIPS-mode module can approve none of a policy's groups.
pub(crate) fn has_groups(policy: Policy) -> bool {
    !lists(policy, base().secure_random.fips()).0.is_empty()
}

/// The policy a configuration runs under, after the FIPS guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyExchange {
    /// The policy in force: the one asked for, or `ClassicalOnly` when the
    /// guard lowered `PreferHybrid`.
    pub(crate) policy: Policy,
    /// Whether the guard lowered it.
    pub(crate) fips_fallback: bool,
}

impl KeyExchange {
    /// The policy that was asked for: the guard lowers only `PreferHybrid`.
    /// A configuration rebuilt for another setting resolves this again, so
    /// the guard's verdict and its note carry over.
    pub(crate) const fn requested(self) -> Policy {
        if self.fips_fallback {
            Policy::PreferHybrid
        } else {
            self.policy
        }
    }
}

/// What the FIPS guard does with a policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FipsGuard {
    /// Nothing: ML-KEM is safe to run, or the policy never runs it.
    Unaffected,
    /// `PreferHybrid` runs as `ClassicalOnly`, with a warning.
    ClassicalFallback,
    /// `HybridRequired` cannot be honoured; the configuration is refused.
    Refused,
}

/// Whether ML-KEM must be kept off (maintainer decision, 2026-12-03).
///
/// The FIPS module's ML-KEM picks its x86-64 assembly when the CPU reports
/// AVX2, and that assembly also uses a BMI2 instruction. On a CPU with AVX2
/// and no BMI2 (mostly virtual machines whose CPU model hides BMI2) the
/// process stops with an illegal instruction the first time ML-KEM runs,
/// which on a hub is while it answers a ClientHello, before any certificate
/// is checked. The non-FIPS library has the fix (aws-lc-sys 0.47); every
/// aws-lc-fips-sys release up to 0.14.4 has not. Remove this guard when a
/// FIPS release gates that assembly on BMI2 as well.
///
/// A pure function of its inputs, so every case is tested on any machine.
pub(crate) const fn fips_guard(policy: Policy, fips: bool, avx2: bool, bmi2: bool) -> FipsGuard {
    if !(fips && avx2 && !bmi2) {
        return FipsGuard::Unaffected;
    }
    match policy {
        Policy::ClassicalOnly => FipsGuard::Unaffected,
        Policy::PreferHybrid => FipsGuard::ClassicalFallback,
        Policy::HybridRequired => FipsGuard::Refused,
    }
}

/// Whether this CPU reports AVX2, and BMI2: the standard library's run-time
/// feature detection. Other architectures have neither.
fn cpu_avx2_bmi2() -> (bool, bool) {
    #[cfg(target_arch = "x86_64")]
    {
        (
            std::arch::is_x86_feature_detected!("avx2"),
            std::arch::is_x86_feature_detected!("bmi2"),
        )
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        (false, false)
    }
}

/// Apply the FIPS guard to the policy a caller asked for.
pub(crate) fn resolve(policy: Policy) -> Result<KeyExchange, ScTlsConfigError> {
    #[cfg(test)]
    if exposure::on() {
        // The guard's inputs as an exposed machine reports them; the lists
        // stay this build's own (see `exposure`).
        let fips = base().secure_random.fips();
        return resolve_from(policy, true, true, false, |policy| lists(policy, fips).0);
    }
    let (avx2, bmi2) = cpu_avx2_bmi2();
    resolve_with(policy, base().secure_random.fips(), avx2, bmi2)
}

/// Tests of a real handshake under the guard's fall-back (#2889): no
/// machine this suite runs on is exposed, and the guard reads the module
/// and the CPU, so a test marks its own thread exposed while it builds a
/// configuration. The guard then decides as on a FIPS-mode module on a CPU
/// with AVX2 and no BMI2, and the configuration is built from this build's
/// own lists for the policy the guard resolved: a fallen-back
/// configuration, as such a machine would build it.
#[cfg(test)]
pub(crate) mod exposure {
    use std::cell::Cell;

    thread_local! {
        static EXPOSED: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether this thread is marked exposed.
    pub(super) fn on() -> bool {
        EXPOSED.get()
    }

    /// Marks this thread exposed until the returned value drops.
    #[must_use]
    pub(crate) struct Exposed(());

    /// Mark this thread exposed.
    pub(crate) fn exposed() -> Exposed {
        EXPOSED.set(true);
        Exposed(())
    }

    impl Drop for Exposed {
        fn drop(&mut self) {
            EXPOSED.set(false);
        }
    }
}

fn resolve_with(
    policy: Policy,
    fips: bool,
    avx2: bool,
    bmi2: bool,
) -> Result<KeyExchange, ScTlsConfigError> {
    resolve_from(policy, fips, avx2, bmi2, |policy| lists(policy, fips).0)
}

/// [`resolve_with`], reading a policy's groups through `groups`. A policy
/// left with no group in this build is refused here, by name, before any
/// configuration is built from an empty list.
fn resolve_from(
    policy: Policy,
    fips: bool,
    avx2: bool,
    bmi2: bool,
    groups: impl Fn(Policy) -> Vec<&'static dyn SupportedKxGroup>,
) -> Result<KeyExchange, ScTlsConfigError> {
    let resolved = guard(policy, fips, avx2, bmi2)?;
    if groups(resolved.policy).is_empty() {
        return Err(ScTlsConfigError::KeyExchangeUnavailable { policy });
    }
    Ok(resolved)
}

fn guard(
    policy: Policy,
    fips: bool,
    avx2: bool,
    bmi2: bool,
) -> Result<KeyExchange, ScTlsConfigError> {
    match fips_guard(policy, fips, avx2, bmi2) {
        FipsGuard::Unaffected => Ok(KeyExchange {
            policy,
            fips_fallback: false,
        }),
        FipsGuard::ClassicalFallback => {
            tracing::warn!(
                "BACnet/SC key exchange falls back to classical groups: the TLS library's FIPS \
                 module cannot run ML-KEM on this CPU (AVX2 without BMI2), so recorded sessions \
                 are not protected against later decryption"
            );
            Ok(KeyExchange {
                policy: Policy::ClassicalOnly,
                fips_fallback: true,
            })
        }
        FipsGuard::Refused => Err(ScTlsConfigError::KeyExchangeUnavailable { policy }),
    }
}

/// The group a finished handshake settled on, in this stack's terms.
pub(crate) fn negotiated(tls: &CommonState) -> Option<Group> {
    tls.negotiated_key_exchange_group()
        .map(|group| Group::from_code_point(u16::from(group.name())))
}

/// The check behind the TLS library's own negotiation: a finished handshake
/// must have settled on a group the policy allows. The library refuses any
/// other outcome itself (a client rejects a group it did not offer, a server
/// picks only from its list), so this keeps the guarantee independent of
/// the library's internals, for one comparison per connection.
pub(crate) fn enforce(
    policy: Policy,
    negotiated: Option<Group>,
) -> Result<(), ScKeyExchangeFailure> {
    match negotiated {
        Some(group) if policy.permits(group) => Ok(()),
        negotiated => Err(ScKeyExchangeFailure::OutsidePolicy { policy, negotiated }),
    }
}

/// The start-up warning for a policy that is not the default, logged once
/// by each hub, hub dialer and direct listener that starts under it.
pub(crate) fn warn_at_start(role: &str, key_exchange: KeyExchange) {
    match key_exchange.policy {
        Policy::PreferHybrid => {}
        Policy::ClassicalOnly if key_exchange.fips_fallback => tracing::warn!(
            "BACnet/SC {role}: key exchange is classical only: the configured prefer-hybrid \
             policy fell back because the TLS library's FIPS module cannot run ML-KEM on this \
             CPU; recorded sessions are not protected against later decryption"
        ),
        Policy::ClassicalOnly => tracing::warn!(
            "BACnet/SC {role}: key exchange is classical only (classical-only policy); \
             recorded sessions are not protected against later decryption"
        ),
        Policy::HybridRequired => tracing::warn!(
            "BACnet/SC {role}: key exchange is hybrid only (hybrid-required policy); this is \
             outside the required TLS profile, which includes plain secp256r1, and peers \
             without a hybrid group are refused"
        ),
    }
}

/// Log the group a dial settled on. Under `prefer-hybrid` a classical group
/// is the state an owner can act on (no hybrid was negotiated), so it logs at
/// info, at most once per throttle interval for the process; the rest is
/// debug.
pub(crate) fn log_dialled(policy: Policy, negotiated: Option<Group>, addr: &str) {
    static CLASSICAL: std::sync::LazyLock<crate::warn_throttle::WarnThrottle> =
        std::sync::LazyLock::new(Default::default);
    let Some(group) = negotiated else { return };
    if policy == Policy::PreferHybrid && !group.post_quantum() && CLASSICAL.note().is_some() {
        tracing::info!(
            "BACnet/SC connection to {addr} uses classical key exchange ({group}): the peer \
             chose a classical group"
        );
    } else {
        tracing::debug!("BACnet/SC connection to {addr} uses key exchange {group}");
    }
}

#[cfg(test)]
#[path = "key_exchange_tests.rs"]
mod tests;
