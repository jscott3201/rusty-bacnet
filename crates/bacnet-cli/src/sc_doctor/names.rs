//! The DNS names and IP addresses a hub's certificate carries, shown beside
//! the doctor's hint for a certificate for another host (#2909).
//!
//! They come from a certificate no one has verified, so they are bounded:
//! at most [`MAX_NAMES`] and a count of the rest, each DNS name cut at
//! [`MAX_NAME_CHARS`] characters. As text, a DNS name is in double quotes
//! with every character outside printable ASCII written as `\u{..}`, as the
//! certificate's subject and issuer are: a name can't move the terminal's
//! cursor, hide what follows it, pass for two names, or pass for another
//! name in look-alike letters. A certificate's DNS names are ASCII, and the
//! name check matches no other. The JSON carries each name as the
//! certificate has it, cut but not escaped, for its writer to escape.

use std::fmt::{self, Write as _};
use std::net::IpAddr;

/// The most names kept; the rest are counted.
pub(crate) const MAX_NAMES: usize = 8;

/// The most characters of one DNS name kept.
pub(crate) const MAX_NAME_CHARS: usize = 64;

/// One name a certificate carries, bounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CertName {
    /// A DNS name's first [`MAX_NAME_CHARS`] characters, as the certificate
    /// has them, and whether the name was cut there.
    Dns {
        /// The characters kept.
        text: String,
        /// Whether the name went on past them.
        cut: bool,
    },
    /// An IP address.
    Ip(IpAddr),
}

impl CertName {
    /// A DNS name, cut at [`MAX_NAME_CHARS`] characters.
    pub(crate) fn dns(text: &str) -> Self {
        match text.char_indices().nth(MAX_NAME_CHARS) {
            Some((end, _)) => Self::Dns {
                text: text[..end].into(),
                cut: true,
            },
            None => Self::Dns {
                text: text.into(),
                cut: false,
            },
        }
    }

    /// The name as the certificate has it, cut but not escaped, with `…`
    /// after a cut DNS name: for the JSON, whose writer escapes.
    pub(crate) fn raw(&self) -> String {
        match self {
            Self::Dns { text, cut: true } => format!("{text}…"),
            Self::Dns { text, cut: false } => text.clone(),
            Self::Ip(address) => address.to_string(),
        }
    }
}

/// A DNS name in double quotes, a quote or a backslash in it escaped with a
/// backslash and every other character outside printable ASCII written as
/// `\u{..}`, with `…` after the closing quote when it was cut; an IP
/// address as it is.
impl fmt::Display for CertName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (text, cut) = match self {
            Self::Ip(address) => return write!(f, "{address}"),
            Self::Dns { text, cut } => (text, *cut),
        };
        f.write_char('"')?;
        for ch in text.chars() {
            match ch {
                '"' | '\\' => write!(f, "\\{ch}")?,
                ' '..='~' => f.write_char(ch)?,
                _ => write!(f, "{}", ch.escape_unicode())?,
            }
        }
        f.write_char('"')?;
        if cut {
            f.write_char('…')?;
        }
        Ok(())
    }
}

/// A certificate's DNS names and IP addresses, bounded, for display only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CertNames {
    /// The first names, in certificate order.
    pub(crate) names: Vec<CertName>,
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
        let kept = checked
            .by_ref()
            .take(MAX_NAMES)
            .filter_map(|name| match name {
                San::Dns(text) => Some(CertName::dns(text)),
                San::Ip(address) => Some(CertName::Ip(*address)),
                _ => None,
            })
            .collect();
        Self {
            names: kept,
            more: checked.count(),
        }
    }
}

impl fmt::Display for CertNames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((first, rest)) = self.names.split_first() else {
            return f.write_str("none: the certificate has no DNS name or IP address");
        };
        write!(f, "{first}")?;
        for name in rest {
            write!(f, ", {name}")?;
        }
        if self.more > 0 {
            write!(f, ", and {} more", self.more)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
