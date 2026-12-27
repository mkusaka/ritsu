//! Whether the kernel has the operations of the driver.
//!
//! Setup alone does not tell. Linux 5.1 can create a ring, but reads and writes
//! came with 5.6, and until then each of them completes with EINVAL.
use io_uring::{opcode, IoUring, Probe};
use std::io;

const NEEDED: [(&str, u8); 3] = [
    ("read", opcode::Read::CODE),
    ("write", opcode::Write::CODE),
    // The marker of the recovery.
    ("nop", opcode::Nop::CODE),
];

pub(super) fn probe(ring: &IoUring) -> io::Result<()> {
    let mut probe = Probe::new();
    let answer = ring.submitter().register_probe(&mut probe);
    judge(answer, |code| probe.is_supported(code))
}

/// Without an answer nothing is known, and a wrong guess fails every request.
/// So any refusal means that the ring is not usable.
pub(crate) fn judge(answer: io::Result<()>, supported: impl Fn(u8) -> bool) -> io::Result<()> {
    let refuse = |message: String| Err(io::Error::new(io::ErrorKind::Unsupported, message));
    match answer {
        // The probe is as old as the reads, and an unknown request is EINVAL.
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            return refuse("io_uring of this kernel is too old, Linux 5.6 is needed".into());
        }
        // A filter allows the setup and not this. Keep its reason.
        Err(error) => return Err(error),
        Ok(()) => {}
    }
    match NEEDED.iter().find(|(_, code)| !supported(*code)) {
        Some((name, _)) => refuse(format!("io_uring of this kernel has no {name}")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        files,
        uring::{Driver, Staging},
    };

    #[test]
    fn an_old_kernel_and_a_missing_operation_are_unsupported() {
        let old = io::Error::from_raw_os_error(22);
        let error = judge(Err(old), |_| true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("5.6"));
        for (name, missing) in NEEDED {
            let error = judge(Ok(()), |code| code != missing).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert!(error.to_string().contains(name));
        }
        judge(Ok(()), |_| true).unwrap();
    }

    #[test]
    fn a_filter_keeps_its_reason() {
        for code in [1, 13, 38] {
            let refused = Err(io::Error::from_raw_os_error(code));
            let error = judge(refused, |_| true).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(code));
        }
    }

    /// The whole setup, with a real ring that seems to have no write.
    #[test]
    #[cfg_attr(miri, ignore = "needs io_uring")]
    fn a_missing_operation_ends_the_setup_and_automatic_choice_falls_back() {
        fn without_write(ring: &IoUring) -> io::Result<()> {
            probe(ring)?;
            judge(Ok(()), |code| code != opcode::Write::CODE)
        }
        let native = |capacity| {
            Driver::start(capacity, None, Staging::Eager, without_write)
                .map(files::Driver::from_native)
        };
        if let Err(error) = Driver::new(2) {
            assert!(std::env::var_os("RITSU_REQUIRE_URING").is_none(), "{error}");
            return;
        }
        let error = files::Driver::choose(files::Policy::Native, 2, native).err();
        let error = error.expect("accepted a ring without write");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("no write"));
        let driver = files::Driver::choose(files::Policy::Auto, 2, native).unwrap();
        assert_eq!(driver.backend(), files::Backend::Blocking);
        driver.shutdown().unwrap();
    }
}
