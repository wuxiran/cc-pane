use super::*;

#[test]
fn host_extensions_are_typed_and_shared_across_clones() {
    #[derive(Debug, PartialEq)]
    struct Marker(&'static str);

    let empty = HostExtensions::new();
    assert!(empty.get::<Marker>().is_none());

    let ext = HostExtensions::new().with(Marker("a")).with(7u32);
    let cloned = ext.clone();
    assert_eq!(cloned.get::<Marker>(), Some(&Marker("a")));
    assert_eq!(cloned.get::<u32>(), Some(&7));
    assert!(cloned.get::<u64>().is_none(), "按确切类型取");
    assert!(std::ptr::eq(
        ext.get::<Marker>().unwrap(),
        cloned.get::<Marker>().unwrap()
    ));

    let replaced = ext.with(Marker("b"));
    assert_eq!(replaced.get::<Marker>(), Some(&Marker("b")));
    assert_eq!(
        cloned.get::<Marker>(),
        Some(&Marker("a")),
        "已克隆出去的不受后来的 with 影响"
    );
}
