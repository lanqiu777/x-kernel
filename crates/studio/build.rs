//! Generate a static asset table from Vite's output. No network, JS runtime
//! or filesystem lookup is needed at application startup.
use std::{env, fmt::Write, fs, path::Path};

fn collect(dir: &Path, table: &mut String) {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|item| item.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        assert!(!path.is_symlink(), "unexpected asset link: {path:?}");
        if path.is_dir() {
            collect(&path, table);
            continue;
        }
        let mime = match path.extension().and_then(|ext| ext.to_str()) {
            Some("js" | "mjs") => "text/javascript; charset=utf-8",
            Some("html") => "text/html; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("txt") => "text/plain; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("webp") => "image/webp",
            Some("png") => "image/png",
            Some("woff2") => "font/woff2",
            _ => panic!("unexpected web asset {path:?}"),
        };
        let route = format!(
            "/{}",
            path.strip_prefix("web")
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/")
        );
        let file = fs::canonicalize(path).unwrap();
        writeln!(
            table,
            "{route:?} => Some(({mime:?}, include_bytes!({file:?}) as &[u8])),"
        )
        .unwrap();
    }
}

fn main() {
    println!("cargo:rerun-if-changed=web");
    assert!(
        Path::new("web/index.html").is_file(),
        "missing Studio UI, run pnpm build in frontend"
    );
    let mut table = String::from("match path {\n");
    collect(Path::new("web"), &mut table);
    table.push_str("_ => None,\n}");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("assets.rs"),
        table,
    )
    .unwrap();
}
