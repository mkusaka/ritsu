use ritsu::io::BufferPool;
#[test]
fn exact_length_and_aligned_reuse() {
    for (len, align) in [(1, 1), (3, 64), (32, 512), (4096, 4096), (4097, 8192)] {
        let pool = BufferPool::new_aligned(2, len, align).unwrap();
        let mut a = pool.try_acquire().unwrap();
        let b = pool.try_acquire().unwrap();
        let address = a.as_ptr().addr();
        assert_eq!(address % align, 0);
        assert_eq!(b.as_ptr().addr() % align, 0);
        assert_ne!(address, b.as_ptr().addr());
        assert_eq!(a.len(), len);
        a.fill(42);
        drop(a);
        let c = pool.try_acquire().unwrap();
        assert_eq!(address, c.as_ptr().addr());
        assert_eq!(c.len(), len);
        assert!(c.iter().all(|&v| v == 0));
    }
}

#[test]
fn invalid_layouts_are_rejected_before_allocation() {
    for (count, size, align) in [
        (0, 32, 8),
        (1, 0, 8),
        (1, 1, 0),
        (1, 8, 3),
        (1, usize::MAX, 2),
        (usize::MAX, 4, 4),
    ] {
        assert_eq!(
            BufferPool::new_aligned(count, size, align)
                .err()
                .unwrap()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}
