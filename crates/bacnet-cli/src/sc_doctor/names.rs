//! The DNS names and IP addresses a hub's certificate carries, shown beside
//! the doctor's hint for a certificate for another host (#2909).
//!
//! They come from a certificate no one has verified, so they are bounded for
//! display: at most [`MAX_NAMES`] and a count of the rest, each DNS name cut
//! at [`MAX_NAME_CHARS`] characters and in double quotes, escaped as the
//! value formatter escapes text (`bacnet_ops::quoted`), so a name can't move
//! the terminal's cursor, hide what follows it or pass for two names.

use std::fmt;

/// The most names shown; the rest are counted.
pub(crate) const MAX_NAMES: usize = 8;

/// The most characters of one DNS name shown.
pub(crate) const MAX_NAME_CHARS: usize = 64;

/// A certificate's DNS names and IP addresses, for display only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CertNames {
    /// The first names, in certificate order, each as shown: a DNS name
    /// quoted and escaped, followed by `…` when cut; an IP address as is.
    pub(crate) shown: Vec<String>,
    /// How many more DNS names and IP addresses the certificate carries.
    pub(crate) more: usize,
}

impl CertNames {
    /// The DNS and IP names of `names`, bounded. The name check reads only
    /// those, so URI and email names are left out.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn of(names: &[bacnet_transport::sc_tls::ScSubjectAltName]) -> Self {
        use bacnet_transport::sc_tls::ScSubjectAltName as San;
        let mut checked = names
            .iter()
            .filter(|name| matches!(name, San::Dns(_) | San::Ip(_)));
        let shown = checked
            .by_ref()
            .take(MAX_NAMES)
            .filter_map(|name| match name {
                San::Dns(text) => Some(dns(text)),
                San::Ip(address) => Some(address.to_string()),
                _ => None,
            })
            .collect();
        Self {
            shown,
            more: checked.count(),
        }
    }
}

/// `text` quoted, its first [`MAX_NAME_CHARS`] characters only, with `…`
/// after the closing quote when it was cut.
pub(crate) fn dns(text: &str) -> String {
    match text.char_indices().nth(MAX_NAME_CHARS) {
        Some((end, _)) => format!("{}…", bacnet_ops::quoted::quote(&text[..end])),
        None => bacnet_ops::quoted::quote(text),
    }
}

impl fmt::Display for CertNames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.shown.is_empty() {
            return f.write_str("none: the certificate has no DNS name or IP address");
        }
        f.write_str(&self.shown.join(", "))?;
        if self.more > 0 {
            write!(f, ", and {} more", self.more)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
