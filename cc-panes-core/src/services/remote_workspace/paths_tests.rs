use super::*;

#[test]
fn windows_paths_stay_inside_the_root() {
    let root = RemoteRoot::new("d:/work/app/").unwrap();
    assert_eq!(root.as_str(), r"D:\work\app");
    assert_eq!(root.name(), "app");
    assert_eq!(
        root.resolve("src/main.rs").unwrap(),
        r"D:\work\app\src\main.rs"
    );
    assert_eq!(root.resolve(r"D:\WORK\app\x").unwrap(), r"D:\WORK\app\x");
    assert_eq!(root.resolve(".").unwrap(), r"D:\work\app");
    for outside in [
        "..",
        r"..\app2\x",
        r"C:\Users",
        r"D:\work\app2",
        "/etc",
        r"\\host\share",
        "a.txt:stream",
    ] {
        assert!(root.resolve(outside).is_err(), "{outside}");
    }
    assert_eq!(sftp_path(root.as_str()), "/D:/work/app");
    assert_eq!(
        RemoteRoot::new("D:/work/APP").unwrap().identity(),
        root.identity()
    );
}

#[test]
fn posix_paths_stay_inside_the_root() {
    let root = RemoteRoot::new("/srv/app").unwrap();
    assert_eq!(root.resolve("a/../b").unwrap(), "/srv/app/b");
    // POSIX 文件名里反斜杠和冒号是普通字符
    assert_eq!(root.resolve(r"a\b:c").unwrap(), r"/srv/app/a\b:c");
    for outside in ["../x", "/srv/app2", "/srv/App", "/"] {
        assert!(root.resolve(outside).is_err(), "{outside}");
    }
    assert!(RemoteRoot::new("relative").is_err());
    assert!(RemoteRoot::new("/").unwrap().resolve("etc/hosts").is_ok());
    assert_eq!(
        RemoteRoot::new("D:\\").unwrap().resolve("a").unwrap(),
        r"D:\a"
    );
}
