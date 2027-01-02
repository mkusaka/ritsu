// Appended to the pinned costgate workload on both revisions.
fn tls_setup(owner: &Owner, n: usize) {
    let authority = tls_fixture::Authority::new();
    let connector = Connector::new(Arc::new(authority.client()));
    let acceptor = Acceptor::new(Arc::new(authority.server("localhost")));
    let connect = || {
        let (left, right) = tls_fixture::pipe(64 * 1024, tls_fixture::SMOOTH, tls_fixture::SMOOTH);
        owner
            .run(try_join(
                connector.connect(tls_fixture::name("localhost"), left),
                acceptor.accept(right),
            ))
            .unwrap()
    };
    drop(connect());
    let mut idle = Vec::with_capacity(n);
    #[cfg(feature = "cost-counts")]
    let before = super::counts::LIVE.load(Relaxed);
    measure(|| {
        for _ in 0..n {
            idle.push(connect());
        }
    });
    #[cfg(feature = "cost-counts")]
    {
        let live = super::counts::LIVE.load(Relaxed) - before;
        assert!(live >= 0);
        println!("idle,{n},{live},{}", std::mem::size_of_val(&idle[0]));
    }
    black_box(idle);
}
