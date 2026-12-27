// The rejection path linearizes at the initial observation. Changed
// words require a successful CAS before exposing the computed result.
#[allow(unused_macros)] // Imported by transition-only proof targets as well.
macro_rules! index_attempt {
    // A selected bit is a candidate only. The losing observation is
    // returned intact so the caller can retry against the current mask.
    (reserve $selection:expr, $id:ident, $remaining:ident, $cas:expr $(,)?) => {
        if let Some(($id, $remaining)) = $selection {
            match $cas {
                Ok(_) => Ok(Some($id)),
                Err(winner) => Err(winner),
            }
        } else {
            Ok(None)
        }
    };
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

// Carry the winning word into the next iteration. The candidate and
// its proposed reply belong to the old iteration and are discarded.
#[allow(unused_macros)]
macro_rules! refresh_word {
    ($current:ident, $attempt:expr) => {
        match $attempt {
            Ok(answer) => Some(answer),
            Err(winner) => {
                $current = winner;
                None
            }
        }
    };
}
