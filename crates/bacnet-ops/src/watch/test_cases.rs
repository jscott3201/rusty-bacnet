//! A claim that holds for hours of paused time in several cases, as a test
//! for each (#3188): all of them in one take minutes on a slow machine.

use std::future::Future;

/// Runs `test` on a paused clock, as `#[tokio::test(start_paused = true)]`
/// does, but on a runtime without I/O. The other asks the system for some at
/// each step of the clock: about half of the time these tests took on macOS.
pub(crate) fn on_paused_time(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build();
    runtime.unwrap().block_on(test);
}

/// A test for each case of the async function `$claim`, in a module of the
/// same name. The cases are the items of an array, `$cases`, each with a name
/// here, so one without a name doesn't compile.
macro_rules! by_case {
    ($claim:ident in $cases:ident: $($case:ident),+ $(,)?) => {
        by_case!(@each $claim $cases [$($case),+] $($case)+);
    };
    (@each $claim:ident $cases:ident $all:tt $($case:ident)+) => {
        mod $claim {
            use super::*;

            $(
                #[test]
                #[allow(unused_variables, reason = "the other cases have a test each")]
                fn $case() {
                    let $all = $cases;
                    $crate::watch::test_cases::on_paused_time(super::$claim($case));
                }
            )+
        }
    };
}

pub(crate) use by_case;
