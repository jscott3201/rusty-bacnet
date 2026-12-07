//! Who a write is recorded as, and where it was sent from: the OS user
//! (the principal of a stdio MCP server and of the TUI's attached sessions,
//! #2988, and the writer of a one-shot `write` or `writem`, #2979), and the
//! local end of the link the audit records name.

use crate::transport::TransportArgs;

/// The OS user running this process. An empty `USER` is unset (#2988): an
/// empty principal is no one's, so its writes couldn't be recorded.
pub(crate) fn principal() -> String {
    principal_from(|name| std::env::var(name).ok())
}

/// [`principal`] from the variables `var` reads.
fn principal_from(var: impl Fn(&str) -> Option<String>) -> String {
    ["USER", "USERNAME"]
        .into_iter()
        .find_map(|name| var(name).filter(|user| !user.is_empty()))
        .unwrap_or_else(|| "local-user".into())
}

/// `url` without what may carry a credential: user information, the query
/// and the fragment.
fn without_secrets(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
            let host = authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host);
            let path = if path.is_empty() {
                String::new()
            } else {
                format!("/{path}")
            };
            format!("{scheme}://{host}{path}")
        }
        None => url.to_string(),
    }
}

/// The link of `args` and its local end, for audit records: `BIP`, `BIP6`,
/// `SC` or `MSTP`, and the address, URL (without credentials) or port.
pub(crate) fn local(args: &TransportArgs) -> (&'static str, String) {
    if let Some(mstp) = &args.mstp {
        ("MSTP", mstp.port.clone())
    } else if args.sc {
        (
            "SC",
            without_secrets(args.sc_url.as_deref().unwrap_or_default()),
        )
    } else if args.ipv6 {
        ("BIP6", "ipv6".into())
    } else {
        ("BIP", format!("{}:{}", args.interface, args.port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty `USER` is unset (#2988): `USERNAME` then names the
    /// principal, and with neither it is `local-user`; it is never empty.
    #[test]
    fn the_principal_is_never_empty() {
        let vars = |user: Option<&str>, username: Option<&str>| {
            let (user, username) = (user.map(String::from), username.map(String::from));
            move |name: &str| match name {
                "USER" => user.clone(),
                "USERNAME" => username.clone(),
                _ => None,
            }
        };
        assert_eq!(principal_from(vars(Some("ops"), Some("win"))), "ops");
        assert_eq!(principal_from(vars(Some(""), Some("win"))), "win");
        assert_eq!(principal_from(vars(Some(""), Some(""))), "local-user");
        assert_eq!(principal_from(vars(None, None)), "local-user");
    }

    /// An SC hub's URL is recorded without what may carry a credential.
    #[test]
    fn a_hub_url_is_recorded_without_credentials() {
        assert_eq!(
            without_secrets("wss://user:pw@hub.example:443/sc?token=abc#x"),
            "wss://hub.example:443/sc"
        );
        assert_eq!(without_secrets("wss://hub.example"), "wss://hub.example");
    }
}
