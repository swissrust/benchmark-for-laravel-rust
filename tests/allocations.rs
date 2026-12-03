#[global_allocator]
static ALLOCATOR: benchmark::Allocator = benchmark::Allocator::system();

#[tokio::test]
async fn with_the_allocator_installed_allocations_are_counted() {
    benchmark::bench("tests.allocating", || async {
        let numbers: Vec<Vec<u8>> = (0..10).map(|_| vec![0; 1024]).collect();
        std::hint::black_box(&numbers);
        Ok::<_, String>(())
    });

    let reports = benchmark::run_code("tests.allocating", 1).await.unwrap();
    let inside = reports[0].inside.unwrap();

    assert!(inside.allocations.unwrap() >= 11.0, "{inside:?}");
    assert!(
        inside.allocated_bytes.unwrap() >= 10.0 * 1024.0,
        "{inside:?}"
    );
}
