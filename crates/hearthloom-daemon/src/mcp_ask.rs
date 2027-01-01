//! The MCP `ask` tool: Hearthloom's Ask, for a key that holds the Ask
//! grant (and the owner), on a node with an AI provider. It runs through
//! the one ask path (`http::run_ask`): a key limited by compartments or
//! bound to an agent asks RESTRICTED (rlm.rs `AskReach::Restricted`), and
//! every ask that comes over MCP is held to `rlm::AskLimits::mcp` — MCP
//! clients drop a tool call that takes longer than about a minute.
//! `tools/list` and `tools/call` agree: a caller that doesn't see it is
//! told it's unknown (`visible`).

use serde_json::{json, Value};

use crate::http::AuthInfo;
use crate::AppState;

pub const NAME: &str = "ask";

/// May this caller ask at all: a key whose grants include Ask, or the
/// owner. Never an ordinary key that isn't the owner's (its `/v1/query` is
/// the owner's too), an ember's or a friend's.
fn granted(auth: &AuthInfo) -> bool {
    match &auth.0 {
        None => true,
        Some(c) => match &c.grants {
            Some(grants) => grants.ask,
            None => crate::http::is_owner_claims(c, false),
        },
    }
}

/// Does `tools/list` show `ask` to this caller: granted, and this node can
/// answer (it has an AI provider).
pub fn visible(state: &AppState, auth: &AuthInfo) -> bool {
    granted(auth) && state.llm.is_some()
}

/// The tool's definition, for those who see it.
pub fn definitions(state: &AppState, auth: &AuthInfo) -> Vec<Value> {
    if !visible(state, auth) {
        return Vec::new();
    }
    vec![json!({
        "name": NAME,
        "description": "Ask a question about what this record holds; Hearthloom looks it up \
            and answers in prose with the memories it rests on. Reads only what this \
            connection may read, says so when the answer needs something that is switched \
            off, and starts nothing. Pass `thread` (from an earlier answer) to ask a follow-up \
            in the same conversation. Takes up to about 45 seconds.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "question": {"type": "string", "description": "The question, in plain words."},
                "thread": {
                    "type": "string",
                    "description": "The `thread` an earlier answer returned, to carry that conversation on."
                },
            },
            "required": ["question"],
        },
        // its title and annotations: mcp.rs `annotations`, the one table
    })]
}

/// `tools/call` for `ask`: `{question, thread?}` → `{answer, citations:
/// [{id, title}], thread}`. A caller that doesn't see the tool gets
/// "unknown tool" — but a node with no AI provider says so plainly, and
/// where Ask runs instead.
pub async fn call(
    state: &AppState,
    auth: &AuthInfo,
    access: Option<&crate::agents::clearance::KeyAccess>,
    args: &Value,
) -> Result<Value, String> {
    if !granted(auth) {
        return Err(format!("unknown tool: {NAME}"));
    }
    if state.llm.is_none() {
        return Ok(error_result(&crate::agents::ask_elsewhere(state).0));
    }
    let Some(question) = args
        .get("question")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
    else {
        return Ok(error_result("ask needs a question"));
    };
    // a scoped key's questions a day (the HTTP route counts them in the
    // middleware; /mcp is exempt there)
    if let Some((claims, grants)) = auth
        .0
        .as_ref()
        .and_then(|c| c.grants.as_ref().map(|g| (c, g)))
    {
        if let Err(message) = crate::http::scoped_key_rate_ok(&claims.id, grants, false, true) {
            return Ok(error_result(&message));
        }
    }
    let thread_ids = match args.get("thread").and_then(Value::as_str).map(str::trim) {
        None | Some("") => Vec::new(),
        Some(thread) => {
            // every turn of it this caller can see (vault-guarded); whose
            // they are is checked by the ask path
            let turns = state.store.ask_thread(thread).unwrap_or_default();
            if turns.is_empty() {
                return Ok(error_result(
                    "there's no conversation with that thread id — leave `thread` out to start one",
                ));
            }
            turns.into_iter().map(|t| t.id).collect()
        }
    };
    let outcome = crate::http::run_ask(
        state,
        auth,
        access,
        question,
        &thread_ids,
        "human:mcp".into(),
        crate::rlm::AskLimits::mcp(),
        &Default::default(),
    )
    .await;
    let answer = match outcome {
        Ok(answer) => answer,
        Err(crate::http::AskError::Refused(why)) => return Ok(error_result(&why)),
        Err(crate::http::AskError::Failed(err)) => return Ok(error_result(&format!("{err:#}"))),
    };
    let cited: Vec<&str> = answer["citations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // what a live lookup of this ask showed: read again, off the runtime
    // (a source can hang)
    let looked = |id: &str| access.is_some() && crate::agents::looks::by_id(id).is_some();
    let titles = match access {
        Some(access) => {
            let ids = cited.iter().filter(|id| looked(id));
            let ids = ids.map(|id| id.to_string()).collect();
            crate::agents::looks::titles_of(state, access, ids).await
        }
        None => Default::default(),
    };
    let citations: Vec<Value> = cited
        .into_iter()
        .map(|id| {
            // read under this request's scope, as everything it was shown
            let title = match looked(id) {
                true => titles.get(id).cloned(),
                false => state.store.episode(id).ok().flatten().map(|e| {
                    hearthloom_core::store::shown_title(&e.source, &e.kind, &e.title).to_string()
                }),
            };
            json!({"id": id, "title": title})
        })
        .collect();
    let mut structured = json!({
        "answer": answer["answer"],
        "citations": citations,
        "thread": answer["thread"],
        "incomplete": answer["incomplete"],
    });
    // what goes back is read by the caller's model: unseen characters dropped
    hearthloom_core::unseen::for_model_json(&mut structured);
    let mut text = structured["answer"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if let Some(list) = structured["citations"].as_array().filter(|l| !l.is_empty()) {
        text.push_str("\n\nIt rests on:");
        for c in list {
            text.push_str(&format!(
                "\n- {} {}",
                c["id"].as_str().unwrap_or(""),
                c["title"].as_str().unwrap_or("")
            ));
        }
    }
    text.push_str(&format!(
        "\n\nthread: {}",
        structured["thread"].as_str().unwrap_or("")
    ));
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
        "isError": false,
    }))
}

pub(crate) fn error_result(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": hearthloom_core::unseen::for_model(message)}],
        "isError": true,
    })
}
