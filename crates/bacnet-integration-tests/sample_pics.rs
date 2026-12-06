//! The website's sample PICS, `website/src/content/docs/project/sample-pics.md`
//! (#1496).
//!
//! It is the full server's own PICS, from `BACnetServer::generate_pics`, for
//! one documented reference configuration:
//!
//! - one object of each constructible type from `bacnet_objects::catalogue`
//!   that the claimed revision defines, with the catalogue's Device swapped
//!   for one carrying the reference identity below;
//! - BACnet/IP and BACnet/SC declared as its data links, and so a claimed
//!   Protocol_Revision of 23, the highest a device with a BACnet/SC port can
//!   claim (#2852): the sample describes a device the stack would start;
//! - router, BBMD and foreign-device registration off;
//! - the BACnet/SC TLS section for the node role under the default
//!   key-exchange policy (#2871), read back from the TLS provider such a
//!   configuration is built with, so generating the page needs the
//!   `sc-tls` feature;
//! - fixed placeholder vendor and model names on the Device, its version
//!   fields set to the release the site describes (from
//!   `website/src/lib/site.mjs`, as for `support.json`), so the file changes
//!   only when the code or the release does. The generator takes these and
//!   the protocol version and revision from the served Device.
//!
//! The server runs on BACnet/IP on loopback just long enough to answer. The
//! generator's Markdown goes in below a banner that names the configuration
//! and says the file describes it alone; its headings move down one level
//! under the page title, between `generated:start` and `generated:end`
//! markers, which give the page the low search weight of the generated
//! reference pages (`DocsMarkdownContent.astro`). The banner is part of the
//! file, so the page's plain-text export carries it too.
//!
//! `cargo run -p bacnet-integration-tests --features sc-tls --example support-tables`
//! writes this file beside `support.json`, and `tests/support_tables.rs`,
//! built with that feature, fails when the committed copy differs from a
//! fresh run.

use std::net::Ipv4Addr;
use std::path::Path;

use bacnet_objects::DeviceIdentity;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::pics::{
    DataLinkSupport, DeviceProfile, NetworkLayerSupport, PicsConfig, PicsScTls,
};
use bacnet_server::server::BACnetServer;
use bacnet_types::enums::ObjectType;
use bacnet_types::protocol_revision::ProtocolRevision;

use crate::support_tables::{FORBIDDEN_WORDS, site_release};

/// Where the generated page goes, relative to the repository root.
pub const OUTPUT: &str = "website/src/content/docs/project/sample-pics.md";

/// The reference configuration's name, as the title and banner give it.
pub const REFERENCE: &str = "catalogue reference configuration";

/// The reference Device's instance. Every catalogue object is instance 1.
const DEVICE_INSTANCE: u32 = 1;

/// A placeholder: a real device uses the vendor identifier ASHRAE assigned
/// its vendor.
const VENDOR_ID: u16 = 0;

const VENDOR_NAME: &str = "Placeholder (reference configuration)";

const MODEL_NAME: &str = "Rusty BACnet catalogue reference";

/// The Protocol_Revision the reference device claims: the highest one a
/// device with the BACnet/SC link it declares can (#2846, #2852).
const CLAIMED: ProtocolRevision = ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT;

type Result<T> = std::result::Result<T, String>;

/// The reference configuration's BACnet/SC TLS declaration: the node role
/// under the default key-exchange policy, read back from the provider a
/// configuration of that policy is built with, and the default hub check
/// (#2855). No key is involved, so the signing line says it depends on the
/// certificate's key.
#[cfg(feature = "sc-tls")]
fn sc_tls() -> Result<PicsScTls> {
    use bacnet_transport::sc::{ScHubCheck, ScKeyExchangePolicy, ScTlsAlgorithms};
    Ok(PicsScTls {
        node: Some(
            ScTlsAlgorithms::for_policy(ScKeyExchangePolicy::default())
                .with_hub_check(ScHubCheck::default()),
        ),
        ..PicsScTls::default()
    })
}

/// Without the TLS library there is nothing to read the declaration from,
/// and a page without it would not be the committed one.
#[cfg(not(feature = "sc-tls"))]
fn sc_tls() -> Result<PicsScTls> {
    Err(
        "the sample PICS reads its BACnet/SC TLS section from the TLS library: \
         build with `--features sc-tls`"
            .into(),
    )
}

/// The PICS settings the reference configuration declares.
fn pics_config() -> Result<PicsConfig> {
    Ok(PicsConfig {
        device_profile: DeviceProfile::Custom("None claimed".into()),
        data_link_layers: vec![DataLinkSupport::BipV4, DataLinkSupport::BacnetSc],
        network_layer: NetworkLayerSupport {
            router: false,
            bbmd: false,
            foreign_device: false,
        },
        sc_tls: sc_tls()?,
        ..PicsConfig::default()
    })
}

/// The catalogue's objects of the types the claimed revision defines, with
/// its Device replaced by one with the reference identity; `version` fills
/// both of its version fields. The types left out are the ones a later
/// revision added, Color and Color Temperature; an object of a type the
/// claim defines that it still keeps out fails the page.
fn database(identity: &DeviceIdentity, version: &str) -> Result<ObjectDatabase> {
    let device = DeviceObject::new(DeviceConfig {
        identity: identity.clone(),
        vendor_name: VENDOR_NAME.into(),
        model_name: MODEL_NAME.into(),
        firmware_revision: version.into(),
        application_software_version: version.into(),
        ..DeviceConfig::default()
    })
    .map_err(|error| format!("reference Device: {error}"))?;
    let mut db = ObjectDatabase::with_protocol_revision(identity.protocol_revision());
    db.add(Box::new(device))
        .map_err(|error| format!("reference Device: {error}"))?;
    for object in bacnet_objects::catalogue::representatives() {
        let object_type = object.object_identifier().object_type();
        if object_type == ObjectType::DEVICE || !CLAIMED.defines_object_type(object_type) {
            continue;
        }
        db.add(object).map_err(|error| error.to_string())?;
    }
    Ok(db)
}

/// The generator's Markdown for the reference configuration.
async fn pics_markdown(version: &str) -> Result<String> {
    let pics_config = pics_config()?;
    // The server below runs on BACnet/IP, so its start doesn't see the
    // BACnet/SC link the PICS declares: hold the claim to that link's limit
    // here, as a server on it would at start.
    pics_config
        .check_claim(CLAIMED)
        .map_err(|error| error.to_string())?;
    let identity = DeviceIdentity::new(DEVICE_INSTANCE, VENDOR_ID)
        .map_err(|error| error.to_string())?
        .with_name("Catalogue reference device")
        .with_protocol_revision(CLAIMED);
    let mut server = BACnetServer::bip_builder()
        .device(identity.clone())
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .database(database(&identity, version)?)
        .build()
        .await
        .map_err(|error| format!("start the reference server: {error}"))?;
    server
        .stop()
        .await
        .map_err(|error| format!("stop the reference server: {error}"))?;
    let pics = server.generate_pics(&pics_config).await;
    // Refused only for a server over BACnet/SC; this one runs on BACnet/IP.
    let pics = pics.map_err(|error| error.to_string())?;
    Ok(pics.generate_markdown())
}

/// Moves every Markdown heading down one level, so the generator's title
/// sits under the page's.
fn demote_headings(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            if line.starts_with('#') {
                format!("#{line}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The whole page, as written: frontmatter, banner, the reference
/// configuration, then the generator's output.
pub fn generate(repo: &Path) -> Result<String> {
    let site = std::fs::read_to_string(repo.join("website/src/lib/site.mjs"))
        .map_err(|error| format!("read site.mjs: {error}"))?
        .replace("\r\n", "\n");
    let release = site_release(&site)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let pics = demote_headings(runtime.block_on(pics_markdown(&release))?.trim_end());
    let text = format!(
        r#"---
title: "Sample PICS: the {REFERENCE}"
description: "Generated PICS output for the {REFERENCE} only, one object of each constructible type on BACnet/IP and BACnet/SC: an example of the generator's output, not a claim for any device."
---

<!-- Generated by crates/bacnet-integration-tests/sample_pics.rs; run `cargo run -p bacnet-integration-tests --features sc-tls --example support-tables`, do not edit. -->

:::caution[Generated sample for the {REFERENCE} only]
This page is the PICS generator's output for the {REFERENCE} described below, and for that configuration alone. It is not a claim for any product or device, nor a test result or a BTL listing. Don't copy it as your device's PICS: [generate one from your own configuration](/rusty-bacnet/integrate/pics/).
:::

[Evaluate and get help](/rusty-bacnet/project/support/) / Sample PICS

## The {REFERENCE}

The PICS below comes from `BACnetServer::generate_pics` on a full server built for this page and nothing else:

- **Claimed revision:** {CLAIMED}, set on the Device identity; a device claims 22 unless it is told otherwise. It is the highest revision a device with a BACnet/SC port can claim for now, so this is a device the stack would start on either data link below.
- **Objects:** one of each type that `bacnet_objects::catalogue::representatives()` constructs and revision {CLAIMED} defines, each instance 1 with the catalogue's placeholder names and units. Color and Color Temperature are left out: a device has to claim revision 24 to hold them, and is refused them otherwise. The catalogue's Device is replaced by Device {DEVICE_INSTANCE} with vendor identifier {VENDOR_ID}, a placeholder.
- **Data links:** BACnet/IP and BACnet/SC, as declared in its `PicsConfig`. The generator doesn't detect data links; the server that produced this page ran on BACnet/IP on loopback.
- **Network layer:** router, BBMD and foreign-device registration off.
- **BACnet/SC TLS:** the node role under the default key-exchange policy, as a TLS configuration of that policy reads back in this build. The sample has no certificate, so the line about signing says it depends on the key. The note under the table is the generator's own, printed because ML-DSA schemes are in the list.
- **Device fields:** the Device's vendor name and model name are placeholders, and its firmware and application versions name v{release}, the release this site describes. The PICS takes these, and the protocol version and revision, from that Device object.
- **Declared fields:** the device profile is left unclaimed.

The file is generated on the `dev` branch, like the [capability tables](/rusty-bacnet/project/conformance/), so it can include object types or services merged after v{release}. [Generate a PICS for your device](/rusty-bacnet/integrate/pics/) explains each section and what you fill in yourself.

<!-- generated:start by crates/bacnet-integration-tests/sample_pics.rs: the PICS generator's output -->

{pics}

<!-- generated:end -->
"#
    );
    let lower = text.to_lowercase();
    if let Some(word) = FORBIDDEN_WORDS.iter().find(|word| lower.contains(*word)) {
        return Err(format!("the sample PICS must not say {word:?}"));
    }
    Ok(text)
}
