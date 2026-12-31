//! A second provider, for tests: it keeps what it is sent. That the shared
//! code runs with it, unchanged, is what keeps Slack out of it.

use std::sync::Mutex;

use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{
    Account, Adapter, Audience, Boxed, Fault, Incoming, Message, Place, Receipt, TokenField, Tokens,
};

#[derive(Default)]
pub struct Mock {
    pub sent: Mutex<Vec<(String, Option<String>, Message)>>,
    /// What the next sends say instead.
    pub faults: Mutex<Vec<Fault>>,
    pub readers: Mutex<Vec<String>>,
    pub looked: Mutex<usize>,
    said: Mutex<Option<mpsc::Sender<Incoming>>>,
}

impl Mock {
    pub fn new() -> Self {
        Mock {
            readers: Mutex::new(vec!["me".into(), "bot".into()]),
            ..Default::default()
        }
    }

    pub async fn writes(&self, person: &str, text: &str) {
        let to = loop {
            if let Some(to) = self.said.lock().unwrap().clone() {
                break to;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        let _ = to
            .send(Incoming {
                workspace: "w".into(),
                person: person.into(),
                place: "dm".into(),
                text: text.into(),
            })
            .await;
    }

    pub fn titles(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter().map(|(_, _, m)| m.title.clone()).collect()
    }
}

impl Adapter for std::sync::Arc<Mock> {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn name(&self) -> &'static str {
        "Mock"
    }

    fn tokens(&self) -> &'static [TokenField] {
        &[TokenField {
            id: "key",
            label: "Key",
            starts: "mk-",
            whence: "nowhere",
        }]
    }

    fn setup(&self) -> Value {
        json!({"steps": [], "pair": "send it", "place": "make one"})
    }

    fn check<'a>(&'a self, _: &'a Tokens) -> Boxed<'a, Result<Account, Fault>> {
        Box::pin(async {
            Ok(Account {
                workspace: "w".into(),
                workspace_name: "Mocks".into(),
                bot: "bot".into(),
            })
        })
    }

    fn listen<'a>(&'a self, _: &'a Tokens, heard: mpsc::Sender<Incoming>) -> Boxed<'a, Fault> {
        *self.said.lock().unwrap() = Some(heard);
        Box::pin(std::future::pending())
    }

    fn audience<'a>(&'a self, _: &'a Tokens, place: &'a str) -> Boxed<'a, Result<Audience, Fault>> {
        *self.looked.lock().unwrap() += 1;
        let people = self.readers.lock().unwrap().clone();
        Box::pin(async move {
            Ok(Audience {
                name: place.into(),
                private: true,
                people,
            })
        })
    }

    fn places<'a>(&'a self, _: &'a Tokens) -> Boxed<'a, Result<Vec<Place>, Fault>> {
        Box::pin(async {
            Ok(vec![Place {
                id: "room".into(),
                name: "room".into(),
            }])
        })
    }

    fn send<'a>(
        &'a self,
        _: &'a Tokens,
        place: &'a str,
        root: Option<&'a str>,
        message: &'a Message,
    ) -> Boxed<'a, Result<Receipt, Fault>> {
        Box::pin(async move {
            let mut faults = self.faults.lock().unwrap();
            if !faults.is_empty() {
                return Err(faults.remove(0));
            }
            let mut sent = self.sent.lock().unwrap();
            sent.push((place.into(), root.map(String::from), message.clone()));
            Ok(Receipt {
                root: root.map_or(format!("m{}", sent.len()), String::from),
            })
        })
    }

    fn find<'a>(
        &'a self,
        _: &'a Tokens,
        _: &'a str,
        root: Option<&'a str>,
        key: &'a str,
        _: i64,
    ) -> Boxed<'a, Result<Option<Receipt>, Fault>> {
        Box::pin(async move {
            let sent = self.sent.lock().unwrap();
            let at = sent.iter().position(|(_, _, m)| m.key == key);
            Ok(at.map(|at| Receipt {
                root: root.map_or(format!("m{}", at + 1), String::from),
            }))
        })
    }
}
