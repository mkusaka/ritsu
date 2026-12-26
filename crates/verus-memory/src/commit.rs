// The rejection path linearizes at the initial observation. Changed
// words require a successful CAS before exposing the computed result.
#[allow(unused_macros)] // Imported by transition-only proof targets as well.
macro_rules! index_attempt {
    ($current:expr, $next:expr, $response:expr, $cas:expr) => {
        if $next == $current {
            Ok($response)
        } else {
            match $cas {
                Ok(_) => Ok($response),
                Err(actual) => Err(actual),
            }
        }
    };
}
