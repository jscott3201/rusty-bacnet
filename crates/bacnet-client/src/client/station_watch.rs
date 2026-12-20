//! Where a confirmed request is awaited (#3149, #3165).
//!
//! The request path (`confirmed_request_inner`) holds nothing of a
//! watch: a client that records its requests starts one here, in the
//! first poll of whatever awaits the path, and a client without a sink
//! pays this one check and polls the path as it always did. Putting the
//! check inside the path cost every request 27 to 33 instructions, by
//! what stopped inlining into it (perf-counts run 50663800157).

/// Await one confirmed request to `$to`, any `ToStation` form: the
/// expression every caller of the sealed trait's `confirmed` uses.
///
/// A MAC's `confirmed` is the request path's own future, with nothing
/// around it. So a client that records its requests (#3149) starts the
/// watch here, in its caller's first poll, and the request path holds
/// none of that: what a client without a sink pays is this one check
/// (#3165). The other forms start it inside their own `confirmed`.
macro_rules! confirmed {
    ($client:expr, $to:expr, $service_choice:expr, $service_data:expr, $attributes:expr $(,)?) => {
        match $crate::client::station::sealed::Sealed::on_this_link($to) {
            Some(mac) if $client.outcomes.is_some() => {
                let target = $crate::client::station::ConfirmedTarget::Local { mac };
                let watched =
                    $client.watched_request(target, $service_choice, $service_data, $attributes);
                watched.await
            }
            _ => {
                $crate::client::station::sealed::Sealed::confirmed(
                    $to,
                    $client,
                    $service_choice,
                    $service_data,
                    $attributes,
                )
                .await
            }
        }
    };
}

/// Await one confirmed request to `$target`, a [`ConfirmedTarget`]: the
/// request path, or for a client that records its requests the watch
/// around it.
///
/// [`ConfirmedTarget`]: super::ConfirmedTarget
macro_rules! confirmed_to {
    ($client:expr, $target:expr, $service_choice:expr, $service_data:expr, $attributes:expr $(,)?) => {
        if $client.outcomes.is_some() {
            let watched =
                $client.watched_request($target, $service_choice, $service_data, $attributes);
            watched.await
        } else {
            $client
                .confirmed_request_inner($target, $service_choice, $service_data, $attributes)
                .await
        }
    };
}

pub(in crate::client) use {confirmed, confirmed_to};
