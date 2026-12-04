//! Check `COOKIE_SECURE` handling in an isolated application process.

use std::{process::Stdio, time::Duration};

use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

fn start(directory: &tempfile::TempDir, cookie_secure: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_hoopline"))
        .env(
            "DATABASE_URL",
            format!(
                "sqlite://{}",
                directory.path().join("config.sqlite").display()
            ),
        )
        .env("PORT", "0")
        .env("PREVIEW_SAMPLE", "0")
        .env("PUSH_ENABLED", "false")
        .env_remove("HOOPLINE_TEST_NOW")
        .env("COOKIE_SECURE", cookie_secure)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[tokio::test]
async fn invalid_cookie_secure_value_stops_startup() {
    let directory = tempfile::tempdir().unwrap();
    let child = start(&directory, "yes");
    let output = timeout(Duration::from_secs(15), child.wait_with_output())
        .await
        .expect("startup did not stop")
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("COOKIE_SECURE must be true or false"),
        "{stderr}"
    );
}

#[tokio::test]
async fn cookie_secure_true_marks_cookies_secure() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = start(&directory, "true");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let address = timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(address) = line.strip_prefix("HOOPLINE_LISTENING=") {
                return address.replace("0.0.0.0", "127.0.0.1");
            }
        }
        panic!("COOKIE_SECURE=true did not start the application");
    })
    .await
    .expect("startup timed out");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .post(format!("http://{address}/users/logout"))
        .header("Sec-Fetch-Site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    let cookies: Vec<_> = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    // The identity cookie and the admin session cookie.
    assert_eq!(cookies.len(), 2, "{cookies:?}");
    for cookie in cookies {
        assert!(cookie.ends_with("; Secure"), "{cookie}");
    }
}
