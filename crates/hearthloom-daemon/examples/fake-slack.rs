//! The stand-in for Slack that the tests use, as a program: for trying
//! Hearthloom's Slack channel on this machine without Slack.
//!
//! `cargo run -p hearthloom-daemon --example fake-slack -- <port>`, then start
//! a throwaway daemon with `HEARTHLOOM_SLACK_API_URL=http://127.0.0.1:<port>/api`.
//! `tests/channels/run.mjs` does all of it.
#[path = "../src/channels/fake_slack.rs"]
mod fake_slack;

#[tokio::main]
async fn main() {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok());
    let fake = fake_slack::Fake::start(port.unwrap_or(0)).await;
    println!("{}", fake.base);
    let _ = tokio::signal::ctrl_c().await;
}
