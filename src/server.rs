use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow};
use brotli::CompressorWriter;
use flate2::Compression;
use flate2::write::GzEncoder;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MIN_COMPRESS_BYTES: usize = 1024;
const WORKER_THREADS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Encoding {
    Identity,
    Gzip,
    Brotli,
}

#[derive(Debug, Clone)]
struct CachedEntry {
    mtime: Option<SystemTime>,
    bytes: Arc<Vec<u8>>,
}

type ResponseCache = RwLock<HashMap<(PathBuf, Encoding), CachedEntry>>;

/// Starts a multi-threaded local static HTTP server on `host:port` serving `web_dir`
/// with clean MIME types and on-the-fly Brotli/Gzip compression.
pub fn serve(web_dir: &Path, host: &str, port: u16) -> Result<()> {
    let root = fs::canonicalize(web_dir)
        .with_context(|| format!("failed to canonicalize web_dir {}", web_dir.display()))?;
    let bind_addr = format!("{host}:{port}");
    let server = Arc::new(
        Server::http(&bind_addr)
            .map_err(|e| anyhow!("failed to bind HTTP server on {bind_addr}: {e}"))?,
    );
    let cache: Arc<ResponseCache> = Arc::new(RwLock::new(HashMap::new()));

    eprintln!(
        "[serve] listening on http://{bind_addr}/ (root: {})",
        root.display()
    );

    let mut handles = Vec::with_capacity(WORKER_THREADS);
    for _ in 0..WORKER_THREADS {
        let srv = Arc::clone(&server);
        let root_dir = root.clone();
        let shared_cache = Arc::clone(&cache);
        handles.push(thread::spawn(move || {
            for req in srv.incoming_requests() {
                handle_request(req, &root_dir, &shared_cache);
            }
        }));
    }

    for h in handles {
        let _ = h.join();
    }
    Ok(())
}

fn handle_request(req: Request, root: &Path, cache: &ResponseCache) {
    let method = req.method().clone();
    if method != Method::Get && method != Method::Head {
        let resp = Response::from_string("Method Not Allowed").with_status_code(StatusCode(405));
        let _ = req.respond(resp);
        return;
    }

    let raw_url = req.url().to_string();
    let Some(file_path) = resolve_safe_path(root, &raw_url) else {
        let resp = Response::from_string("Not Found").with_status_code(StatusCode(404));
        let _ = req.respond(resp);
        return;
    };

    let Ok(meta) = fs::metadata(&file_path) else {
        let resp = Response::from_string("Not Found").with_status_code(StatusCode(404));
        let _ = req.respond(resp);
        return;
    };
    if !meta.is_file() {
        let resp = Response::from_string("Not Found").with_status_code(StatusCode(404));
        let _ = req.respond(resp);
        return;
    }

    let mime = mime_for_path(&file_path);
    let compressible = is_compressible(&file_path) && meta.len() >= MIN_COMPRESS_BYTES as u64;
    let encoding = if compressible {
        negotiate_encoding(&req)
    } else {
        Encoding::Identity
    };

    let mtime = meta.modified().ok();
    let payload = match load_or_compress(&file_path, encoding, mtime, cache) {
        Ok(b) => b,
        Err(_) => {
            let resp =
                Response::from_string("Internal Server Error").with_status_code(StatusCode(500));
            let _ = req.respond(resp);
            return;
        }
    };

    let body = if method == Method::Head {
        Vec::new()
    } else {
        (*payload).clone()
    };

    let mut resp = Response::from_data(body).with_status_code(StatusCode(200));
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes()) {
        resp.add_header(h);
    }
    if let Ok(h) = Header::from_bytes(&b"Vary"[..], &b"Accept-Encoding"[..]) {
        resp.add_header(h);
    }
    if let Ok(h) = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]) {
        resp.add_header(h);
    }
    let cache_ctrl = if raw_url.starts_with("/data/") {
        "public, max-age=300"
    } else {
        "no-cache"
    };
    if let Ok(h) = Header::from_bytes(&b"Cache-Control"[..], cache_ctrl.as_bytes()) {
        resp.add_header(h);
    }
    match encoding {
        Encoding::Brotli => {
            if let Ok(h) = Header::from_bytes(&b"Content-Encoding"[..], &b"br"[..]) {
                resp.add_header(h);
            }
        }
        Encoding::Gzip => {
            if let Ok(h) = Header::from_bytes(&b"Content-Encoding"[..], &b"gzip"[..]) {
                resp.add_header(h);
            }
        }
        Encoding::Identity => {}
    }

    let _ = req.respond(resp);
}

fn load_or_compress(
    path: &Path,
    encoding: Encoding,
    mtime: Option<SystemTime>,
    cache: &ResponseCache,
) -> Result<Arc<Vec<u8>>> {
    let key = (path.to_path_buf(), encoding);
    if let Ok(guard) = cache.read()
        && let Some(entry) = guard.get(&key)
        && entry.mtime == mtime
    {
        return Ok(Arc::clone(&entry.bytes));
    }

    let raw = fs::read(path)?;
    let encoded = match encoding {
        Encoding::Identity => raw,
        Encoding::Brotli => compress_brotli(&raw)?,
        Encoding::Gzip => compress_gzip(&raw)?,
    };
    let arc = Arc::new(encoded);

    if let Ok(mut guard) = cache.write() {
        // Bound cache entries to avoid unbounded memory growth
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(
            key,
            CachedEntry {
                mtime,
                bytes: Arc::clone(&arc),
            },
        );
    }
    Ok(arc)
}

fn compress_brotli(input: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4);
    {
        let mut writer = CompressorWriter::new(&mut out, 4096, 4, 22);
        writer.write_all(input)?;
    }
    Ok(out)
}

fn compress_gzip(input: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(input.len() / 4), Compression::fast());
    encoder.write_all(input)?;
    Ok(encoder.finish()?)
}

fn negotiate_encoding(req: &Request) -> Encoding {
    for header in req.headers() {
        if header.field.equiv("Accept-Encoding") {
            let val = header.value.as_str().to_ascii_lowercase();
            if val.split(',').any(|tok| tok.trim().starts_with("br")) {
                return Encoding::Brotli;
            }
            if val.split(',').any(|tok| tok.trim().starts_with("gzip")) {
                return Encoding::Gzip;
            }
        }
    }
    Encoding::Identity
}

/// Resolves a URL path safely within `root`, blocking directory traversal (`..`) and null bytes.
pub(crate) fn resolve_safe_path(root: &Path, raw_url: &str) -> Option<PathBuf> {
    let path_only = raw_url.split(['?', '#']).next().unwrap_or("/");
    if path_only.contains('\0') || path_only.contains('\\') {
        return None;
    }

    let rel = if path_only == "/" || path_only.is_empty() {
        "index.html"
    } else {
        path_only.trim_start_matches('/')
    };

    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    let candidate = root.join(clean);
    let canonical = fs::canonicalize(&candidate).ok()?;
    if canonical.starts_with(root) {
        Some(canonical)
    } else {
        None
    }
}

pub(crate) fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn is_compressible(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("html" | "htm" | "css" | "js" | "mjs" | "json" | "svg" | "txt")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    #[test]
    fn test_resolve_safe_path_blocks_traversal() {
        let tmp = std::env::temp_dir().join(format!("nyc-rs-srv-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("data")).unwrap();
        fs::write(tmp.join("index.html"), "<h1>ok</h1>").unwrap();
        fs::write(tmp.join("data/meta.json"), "{}").unwrap();
        let root = fs::canonicalize(&tmp).unwrap();

        assert_eq!(
            resolve_safe_path(&root, "/").unwrap(),
            root.join("index.html")
        );
        assert_eq!(
            resolve_safe_path(&root, "/data/meta.json?v=1").unwrap(),
            root.join("data/meta.json")
        );
        assert!(resolve_safe_path(&root, "/../etc/passwd").is_none());
        assert!(resolve_safe_path(&root, "/data/../../etc/passwd").is_none());
        assert!(resolve_safe_path(&root, "/data/missing.json").is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_mime_types_and_live_http_response() {
        assert_eq!(
            mime_for_path(Path::new("meta.json")),
            "application/json; charset=utf-8"
        );
        assert_eq!(
            mime_for_path(Path::new("app.js")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            mime_for_path(Path::new("styles.css")),
            "text/css; charset=utf-8"
        );

        let tmp = std::env::temp_dir().join(format!("nyc-rs-srv-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let big_json = format!(
            "{{\"items\":[{}]}}",
            "\"test\",".repeat(300).trim_end_matches(',')
        );
        fs::write(tmp.join("test.json"), &big_json).unwrap();
        let root = fs::canonicalize(&tmp).unwrap();

        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let addr = server.server_addr().to_ip().unwrap();
        let cache: Arc<ResponseCache> = Arc::new(RwLock::new(HashMap::new()));

        let srv_clone = Arc::clone(&server);
        let root_clone = root.clone();
        let cache_clone = Arc::clone(&cache);
        let handle = thread::spawn(move || {
            if let Ok(req) = srv_clone.recv() {
                handle_request(req, &root_clone, &cache_clone);
            }
        });

        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .write_all(
                b"GET /test.json HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: br, gzip\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        handle.join().unwrap();

        let resp_str = String::from_utf8_lossy(&buf);
        assert!(resp_str.starts_with("HTTP/1.1 200 OK"));
        assert!(resp_str.contains("application/json; charset=utf-8"));
        assert!(
            resp_str
                .to_ascii_lowercase()
                .contains("content-encoding: br")
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
