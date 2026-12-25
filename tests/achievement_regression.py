"""Check the Discord Says requests and failure hint. Never contact Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/achievement.rs").read_text()
helper = source[source.index("/// Both activity POSTs"):source.index("/// Deletes the grants")]
fixture = r'''
use std::{cell::RefCell, future::Future, task::{Context, Poll, Waker}};
enum HttpMethod { Post }
struct HttpRequest { method: HttpMethod, url: String, headers: Vec<(String, String)>, body: Option<Vec<u8>> }
struct Reply { status: u16, body: Vec<u8> }
thread_local! { static SENT: RefCell<Vec<Vec<(String, String)>>> = const { RefCell::new(Vec::new()) }; }
async fn fetch(request: HttpRequest) -> Result<Reply, String> {
    SENT.with_borrow_mut(|sent| sent.push(request.headers));
    Ok(Reply { status: 200, body: Vec::new() })
}
struct Value;
impl Value { fn parse(_: &str) -> Option<Self> { Some(Self) } }
fn text(_: &Value, _: &[&str]) -> Option<String> { Some("token".into()) }
fn quoted(text: &str) -> String { format!("\"{text}\"") }
fn run<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) { Poll::Ready(value) => value, Poll::Pending => panic!("pending") }
}
'''
tests = r'''
#[test]
fn progress_names_the_quest_and_activity_like_authorize_does() {
    let token = run(discordsays_authorize("7", "9", "code", "https://9.discordsays.com/")).unwrap();
    run(report_progress("7", "9", &token, "https://9.discordsays.com/", 1)).unwrap();
    SENT.with_borrow(|sent| {
        for name in ["X-Discord-Quest-ID", "Referer"] {
            let value = |headers: &[(String, String)]| headers.iter().find(|header| header.0 == name).map(|header| header.1.clone());
            assert!(value(&sent[0]).is_some());
            assert_eq!(value(&sent[1]), value(&sent[0]), "{name}");
        }
    });
}

#[test]
fn server_errors_suggest_disabling_the_bypass() {
    for status in [500, 503, 599] {
        let message = progress_error(status);
        assert!(message.contains(&format!("HTTP {status}")));
        assert_eq!(message, format!("discordsays progress returned HTTP {status} · turn off achievement bypass"));
    }
}

#[test]
fn other_errors_keep_their_original_message() {
    assert_eq!(progress_error(403), "discordsays progress returned HTTP 403");
}
'''
output = root / "cache/achievement-tests"
output.mkdir(parents=True, exist_ok=True)
source_file = output / "achievement.rs"
source_file.write_text(fixture + helper + tests)
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(source_file), "-o", str(output / "achievement-tests")], check=True)
raise SystemExit(subprocess.run([str(output / "achievement-tests")]).returncode)
