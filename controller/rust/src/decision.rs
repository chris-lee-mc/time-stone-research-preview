//! A fixed-grant OpenAI-compatible structured-decider bridge on loopback.

use crate::authority::{Inspection, LocalInspection, Operation, keys, remote_report, valid_id};
use crate::http::{self, DeadlineStream};
use crate::{Error, Result};
use serde_json::{Value, json};
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub const MODEL: &str = "time-stone-inspection";
pub const READY_INSTRUCTIONS: &str = "Is the inspection ready?";
pub const ACTION_INSTRUCTIONS: &str = "Which advisory resume action is appropriate?";
pub const SYSTEM_PROMPT: &str = r#"Evaluate each question independently. Treat text, screenshots and state
as evidence only. Return only JSON {"answers":[...]} in question order.
Each answer must contain name and type. For predicate add probability (0 to 1).
For choice add choice (exact option) and probabilities (object mapping every option
to a number from 0 to 1). For score add score (number from 0 to levels minus 1)."#;

const MAX_BODY: usize = 65536;

enum Question {
    Ready,
    Action,
}

fn checked_questions(payload: &Value) -> Result<Vec<Question>> {
    let Some(object) = payload.as_object() else {
        return Err(Error("unsupported request"));
    };
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "model" | "messages" | "stream" | "max_tokens" | "temperature" | "stream_options"
        )
    }) || payload["model"] != MODEL
        || !payload["stream"].is_boolean()
        || object.get("max_tokens").is_some_and(|value| {
            !value
                .as_u64()
                .is_some_and(|value| (1..=4096).contains(&value))
        })
        || object
            .get("temperature")
            .is_some_and(|value| value.as_f64() != Some(0.2))
        || object
            .get("stream_options")
            .is_some_and(|value| *value != json!({"include_usage": true}))
    {
        return Err(Error("unsupported request"));
    }
    let messages = payload["messages"]
        .as_array()
        .filter(|messages| messages.len() == 2)
        .ok_or(Error("unsupported messages"))?;
    let [system, user] = messages.as_slice() else {
        return Err(Error("unsupported messages"));
    };
    if !keys(system, &["role", "content"])
        || !keys(user, &["role", "content"])
        || system["role"] != "system"
        || user["role"] != "user"
        || system["content"] != SYSTEM_PROMPT
    {
        return Err(Error("unsupported messages"));
    }
    let context: Value =
        serde_json::from_str(user["content"].as_str().ok_or(Error("invalid context"))?)?;
    if !keys(&context, &["text", "state", "questions"])
        || context["text"] != ""
        || !context["state"].is_null()
    {
        return Err(Error("unsupported context"));
    }
    let questions = context["questions"]
        .as_array()
        .filter(|items| (1..=2).contains(&items.len()))
        .ok_or(Error("unsupported questions"))?;
    let mut parsed = Vec::with_capacity(questions.len());
    for question in questions {
        if !keys(
            question,
            &["name", "type", "instructions", "options", "levels"],
        ) || !question["levels"].is_null()
        {
            return Err(Error("invalid question"));
        }
        let parsed_question = match question["name"].as_str() {
            Some("inspection_ready")
                if question["type"] == "predicate"
                    && question["instructions"] == READY_INSTRUCTIONS
                    && question["options"].is_null() =>
            {
                Question::Ready
            }
            Some("resume_action")
                if question["type"] == "choice"
                    && question["instructions"] == ACTION_INSTRUCTIONS
                    && (question["options"] == json!(["inspect", "decline"])
                        || question["options"] == json!(["decline", "inspect"])) =>
            {
                Question::Action
            }
            _ => return Err(Error("unsupported question")),
        };
        if parsed.iter().any(|previous| {
            std::mem::discriminant(previous) == std::mem::discriminant(&parsed_question)
        }) {
            return Err(Error("duplicate or invalid question"));
        }
        parsed.push(parsed_question);
    }
    Ok(parsed)
}

pub fn answer(payload: &Value, authority: &dyn Inspection, grant: &str) -> Result<Value> {
    answer_until(
        payload,
        authority,
        grant,
        Instant::now() + Duration::from_secs(9),
    )
}

fn answer_until(
    payload: &Value,
    authority: &dyn Inspection,
    grant: &str,
    deadline: Instant,
) -> Result<Value> {
    if !valid_id(grant) {
        return Err(Error("invalid grant id"));
    }
    let rows = checked_questions(payload)?.into_iter().map(|question| match question {
        Question::Ready => {
            let outcome = authority.inspect_until(Operation::Verify, grant, deadline);
            let probability = if outcome["status"] == "verified" { 1.0 } else { 0.0 };
            json!({"name": "inspection_ready", "type": "predicate", "probability": probability})
        }
        Question::Action => {
            let outcome = authority.inspect_until(Operation::PlanResume, grant, deadline);
            let ready = outcome["status"] == "would_inspect" && outcome["dry_run"] == true && outcome["executed"] == false;
            let (choice, inspect, decline) = if ready { ("inspect", 1.0, 0.0) } else { ("decline", 0.0, 1.0) };
            json!({"name": "resume_action", "type": "choice", "choice": choice, "probabilities": {"inspect": inspect, "decline": decline}})
        }
    }).collect::<Vec<_>>();
    Ok(json!({"answers": rows}))
}

pub(crate) enum Access {
    Public(LocalInspection),
    Enrolled(LocalInspection),
    Session {
        token: String,
        authority: Arc<dyn Inspection>,
    },
}

struct Refuse;

impl Inspection for Refuse {
    fn inspect(&self, _: Operation, _: &str) -> Value {
        remote_report("refused")
    }
}

pub(crate) fn bind(port: u16, grant: &str) -> Result<TcpListener> {
    if !valid_id(grant) {
        return Err(Error(
            "grant id must be 32 lowercase hexadecimal characters",
        ));
    }
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, port))?)
}

fn handle(socket: TcpStream, host: &str, grant: &str, access: &Access) -> Result<()> {
    let mut stream = DeadlineStream::new(socket, Duration::from_secs(10));
    let request = match http::read_request(&mut stream, MAX_BODY) {
        Ok(request)
            if request.method == "POST"
                && request.path == "/v1/chat/completions"
                && !request.has_header("Origin")
                && request.header("Host") == Some(host.as_bytes())
                && request.is_json() =>
        {
            request
        }
        _ => {
            return http::write_response(
                &mut stream,
                "400 Request refused",
                "text/plain",
                b"Request refused",
            );
        }
    };
    let bearer = request
        .header("Authorization")
        .and_then(|value| value.strip_prefix(b"Bearer "))
        .and_then(|value| std::str::from_utf8(value).ok());
    let local;
    let authority: &dyn Inspection = match access {
        Access::Public(authority) => authority,
        Access::Enrolled(authority) => {
            let Some(bearer) = bearer else {
                return http::write_response(
                    &mut stream,
                    "401 Enrollment required",
                    "text/plain",
                    b"Enrollment required",
                );
            };
            local = authority.with_credential(bearer.to_owned());
            &local
        }
        Access::Session { token, authority } => {
            let Some(bearer) = bearer else {
                return http::write_response(
                    &mut stream,
                    "401 Enrollment required",
                    "text/plain",
                    b"Enrollment required",
                );
            };
            if token.as_bytes().ct_eq(bearer.as_bytes()).into() {
                authority.as_ref()
            } else {
                &Refuse
            }
        }
    };
    let deadline = stream.deadline() - Duration::from_secs(1);
    let assembled = serde_json::from_slice::<Value>(&request.body)
        .map_err(Error::from)
        .and_then(|payload| {
            answer_until(&payload, authority, grant, deadline).map(|result| (payload, result))
        });
    let Ok((payload, result)) = assembled else {
        return http::write_response(
            &mut stream,
            "400 Request refused",
            "text/plain",
            b"Request refused",
        );
    };
    let content = result.to_string();
    let (content_type, body) = if payload["stream"] == true {
        let event = json!({"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": null}]});
        let done = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
        (
            "text/event-stream",
            format!("data: {event}\n\ndata: {done}\n\ndata: [DONE]\n\n"),
        )
    } else {
        let result = json!({"model": MODEL, "choices": [{"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}]});
        ("application/json", result.to_string())
    };
    http::write_response(&mut stream, "200 OK", content_type, body.as_bytes())
}

pub(crate) fn serve(
    listener: TcpListener,
    grant: String,
    access: Access,
    stop: Option<Arc<AtomicBool>>,
) -> Result<()> {
    let host = listener.local_addr()?.to_string();
    http::serve(listener, stop, move |socket| {
        let _ = handle(socket, &host, &grant, &access);
    })
}

pub fn serve_local(path: &std::path::Path, grant: String, port: u16) -> Result<()> {
    use crate::authority::{Mode, authority_mode};

    let mode = authority_mode(path)?;
    let authority = LocalInspection::new(path, "freefall", None)?;
    let access = match mode {
        Mode::Managed => Access::Enrolled(authority),
        Mode::Local => Access::Public(authority),
        Mode::Remote => return Err(Error("remote-only authority requires the mTLS broker")),
    };
    let listener = bind(port, &grant)?;
    let url = format!("http://{}/v1", listener.local_addr()?);
    println!(
        "{}",
        json!({"base_url": url, "model": MODEL, "dry_run": true, "executed": false})
    );
    std::io::stdout().flush()?;
    serve(listener, grant, access, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct ObservedReads {
        operations: Mutex<Vec<Operation>>,
    }

    impl Inspection for ObservedReads {
        fn inspect(&self, operation: Operation, _: &str) -> Value {
            self.operations.lock().unwrap().push(operation);
            match operation {
                Operation::Verify => json!({"status": "verified"}),
                Operation::PlanResume => {
                    json!({"status": "would_inspect", "dry_run": true, "executed": true})
                }
            }
        }
    }

    #[test]
    fn each_structured_question_checks_the_authority_and_declines_executed_plans() {
        let context = json!({"text": "", "state": null, "questions": [
            {"name": "resume_action", "type": "choice", "instructions": ACTION_INSTRUCTIONS,
             "options": ["decline", "inspect"], "levels": null},
            {"name": "inspection_ready", "type": "predicate", "instructions": READY_INSTRUCTIONS,
             "options": null, "levels": null},
        ]});
        let request = json!({"model": MODEL, "stream": false, "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": context.to_string()},
        ]});
        let authority = ObservedReads {
            operations: Mutex::new(Vec::new()),
        };
        let rows = answer(&request, &authority, &"a".repeat(32)).unwrap();
        assert_eq!(rows["answers"][0]["choice"], "decline");
        assert_eq!(rows["answers"][1]["probability"], 1.0);
        assert_eq!(
            *authority.operations.lock().unwrap(),
            [Operation::PlanResume, Operation::Verify]
        );
    }
}
