//! Devin Provider through its public interface (ticket #16): the Devin CLI's credentials.toml is a
//! Detected Account (read only), its usage read is one GetUserStatus POST to server.codeium.com or
//! the CLI's https api_server_url, and a refused key is a broken login.

use headroom_core::{HttpResponse, Provider, ProviderError, ProviderId, RecordedTransport, UnixTime};
use headroom_providers::DevinProvider;

const STATUS: &str = "https://server.codeium.com/exa.seat_management_pb.SeatManagementService/GetUserStatus";
const NOW: UnixTime = UnixTime(1_774_000_000);

fn creds(name: &str, text: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("headroom-devin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("credentials.toml");
    std::fs::write(&p, text).unwrap();
    p
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/devin/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

#[test]
fn cli_login_is_a_detected_account_read_from_the_default_server() {
    let path = creds("default", "windsurf_api_key = \"devin-session-token$abc\"\n");
    let before = std::fs::read(&path).unwrap();
    let provider = DevinProvider::with_credentials(Some(path.clone()));
    let found = provider.detect().unwrap();
    assert_eq!(found.len(), 1);
    let a = &found[0];
    assert_eq!(a.provider, ProviderId::Devin);
    assert_eq!(a.source, path);
    assert_eq!(a.access_token.expose(), "devin-session-token$abc");
    let http = RecordedTransport::new().respond(STATUS, HttpResponse::json(200, fixture("full.json")));
    let report = provider.read_usage(a, &http, NOW).unwrap();
    assert_eq!(report.windows.len(), 2);
    assert_eq!(http.requests(), vec![STATUS.to_string()]);
    // Read only: the CLI's file is untouched.
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn the_cli_api_server_url_is_used_for_its_login() {
    let path = creds(
        "server",
        "windsurf_api_key = \"k\"\napi_server_url = \"https://devin.corp.example/\"\n",
    );
    let provider = DevinProvider::with_credentials(Some(path));
    let a = provider.detect().unwrap().remove(0);
    let url = "https://devin.corp.example/exa.seat_management_pb.SeatManagementService/GetUserStatus";
    let http = RecordedTransport::new().respond(url, HttpResponse::json(200, fixture("no_quota.json")));
    provider.read_usage(&a, &http, NOW).unwrap();
    assert_eq!(http.requests(), vec![url.to_string()]);
}

#[test]
fn no_file_is_no_account_and_a_bad_file_is_a_detection_error() {
    let missing = std::env::temp_dir().join("headroom-devin-none/credentials.toml");
    assert!(
        DevinProvider::with_credentials(Some(missing))
            .detect()
            .unwrap()
            .is_empty()
    );
    for (name, text) in [
        ("nokey", "api_server_url = \"https://x\"\n"),
        (
            "http",
            "windsurf_api_key = \"k\"\napi_server_url = \"http://plain.example\"\n",
        ),
        ("nottoml", "windsurf_api_key = \n"),
    ] {
        let err = DevinProvider::with_credentials(Some(creds(name, text)))
            .detect()
            .unwrap_err();
        assert_eq!(err.provider, ProviderId::Devin, "{name}");
    }
}

#[test]
fn a_refused_key_is_a_broken_login() {
    let path = creds("refused", "windsurf_api_key = \"k\"\n");
    let provider = DevinProvider::with_credentials(Some(path));
    let a = provider.detect().unwrap().remove(0);
    let http = RecordedTransport::new().respond(STATUS, HttpResponse::json(401, "{}"));
    let err = provider.read_usage(&a, &http, NOW).unwrap_err();
    assert!(matches!(err, ProviderError::LoginBroken { .. }), "{err:?}");
}
