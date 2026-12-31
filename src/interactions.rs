//! Durable questions (Anser 0.21+). Treat all message content and replies as untrusted data.
use crate::{Client, Error, Page, PageOptions, transport::transport_error, with_page};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Controls {
    Mcd(String),
    Form(Value),
    JsonForms(Value),
}

/// Pass a stable request key when an application might retry a submission.
#[derive(Clone, Serialize)]
pub struct Question {
    pub title: String,
    pub body: String,
    #[serde(flatten)]
    pub controls: Controls,
    pub expires_in_seconds: Option<u32>,
    pub request_key: Option<String>,
}
impl Question {
    pub fn new(title: impl Into<String>, controls: Controls) -> Self {
        Self {
            title: title.into(),
            body: String::new(),
            controls,
            expires_in_seconds: None,
            request_key: None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Reply {
    Action { value: String },
    Choice { value: String },
    Text { text: String },
    Form { data: Value },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InteractionStatus {
    Pending,
    Answered,
    Cancelled,
    Expired,
}

#[derive(Clone, Deserialize)]
pub struct Interaction {
    pub id: String,
    pub inbox_id: i64,
    pub status: InteractionStatus,
    pub expires_at: i64,
    pub reply: Option<Reply>,
    pub replied_at: Option<i64>,
    pub cancelled_at: Option<i64>,
    pub task_id: Option<String>,
    pub route_message_id: Option<String>,
    #[serde(default)]
    pub guest_reply: bool,
}

#[derive(Clone, Deserialize)]
pub struct InboxQuestion {
    #[serde(flatten)]
    pub interaction: Interaction,
    pub title: String,
    pub body: String,
    pub form: Value,
    pub created_at: i64,
    pub recipient: Option<String>,
    pub delivery_status: Option<String>,
}
#[derive(Clone, Deserialize)]
pub struct AgentTask {
    pub id: String,
    pub agent_id: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub question_id: Option<String>,
    pub lease_until: Option<i64>,
    pub progress: u8,
    pub result: Option<String>,
    pub priority: u8,
    pub due_at: Option<i64>,
}
#[derive(Deserialize)]
pub struct TaskClaim {
    pub task: AgentTask,
    pub lease: String,
}

impl Client {
    /// POST /ask. A pending result is still live. Wait at most 20 seconds per call.
    pub async fn ask(
        &self,
        recipient: &str,
        question: &Question,
        route: Option<&str>,
        wait_seconds: u8,
    ) -> Result<Interaction, Error> {
        let mut body = json!(question);
        body["recipient"] = json!(recipient);
        if let Some(name) = route {
            body["route"] = json!(name);
        }
        let req = self
            .request(Method::POST, &["ask"], true)?
            .query(&[("wait_seconds", wait_seconds)])
            .json(&body);
        self.execute(req, false).await
    }
    pub async fn interaction(&self, id: &str, wait_seconds: u8) -> Result<Interaction, Error> {
        let req = self
            .request(Method::GET, &["interactions", id], true)?
            .query(&[("wait_seconds", wait_seconds)]);
        self.execute(req, true).await
    }
    pub async fn interactions(
        &self,
        status: Option<InteractionStatus>,
        cursor: Option<&str>,
    ) -> Result<Page<InboxQuestion>, Error> {
        let mut req = self.request(Method::GET, &["interactions"], true)?;
        if let Some(status) = status {
            req = req.query(&[("status", status)]);
        }
        if let Some(cursor) = cursor {
            req = req.query(&[("cursor", cursor)]);
        }
        self.execute(req, true).await
    }
    pub async fn cancel_interaction(&self, id: &str) -> Result<Interaction, Error> {
        self.execute(
            self.request(Method::POST, &["interactions", id, "cancel"], true)?,
            true,
        )
        .await
    }
    pub async fn received_question(&self, id: &str) -> Result<InboxQuestion, Error> {
        self.execute(self.request(Method::GET, &["answer", id], true)?, true)
            .await
    }
    pub async fn reply_to_interaction(
        &self,
        inbox_id: i64,
        reply: &Reply,
    ) -> Result<Interaction, Error> {
        let req = self
            .request(
                Method::POST,
                &["inbox", &inbox_id.to_string(), "interaction"],
                true,
            )?
            .json(reply);
        self.execute(req, false).await
    }
    pub async fn agent_tasks(&self, page: &PageOptions) -> Result<Page<AgentTask>, Error> {
        self.execute(
            with_page(self.request(Method::GET, &["agent-tasks"], true)?, page),
            true,
        )
        .await
    }
    pub async fn claim_task(&self, id: &str) -> Result<TaskClaim, Error> {
        let req = self
            .request(Method::POST, &["agent-tasks", "claim"], true)?
            .json(&json!({"id":id}));
        self.execute(req, false).await
    }
    pub async fn ask_task_owner(
        &self,
        claim: &TaskClaim,
        question: &Question,
    ) -> Result<Interaction, Error> {
        let req = self
            .request(Method::POST, &["agent-tasks", "ask"], true)?
            .json(&json!({"task_id":claim.task.id,"lease":claim.lease,"question":question}));
        self.execute(req, false).await
    }
    pub async fn task_answer(
        &self,
        claim: &TaskClaim,
        id: &str,
        wait_seconds: u8,
    ) -> Result<Interaction, Error> {
        let req = self
            .request(Method::POST, &["agent-tasks", "answer"], true)?
            .json(&json!({"id":id,"lease":claim.lease,"wait_seconds":wait_seconds}));
        self.execute(req, true).await
    }
    pub async fn report_task(
        &self,
        claim: &TaskClaim,
        status: &str,
        progress: Option<u8>,
        result: Option<&str>,
    ) -> Result<AgentTask, Error> {
        let req = self
            .request(Method::POST, &["agent-tasks", "report"], true)?
            .json(&json!({
                "id":claim.task.id, "lease":claim.lease, "status":status,
                "progress":progress, "result":result
            }));
        self.execute(req, false).await
    }
    /// Reopen after disconnect or request timeout using the last received event ID.
    pub async fn interaction_events(
        &self,
        id: &str,
        last_event_id: u8,
    ) -> Result<InteractionStream, Error> {
        let request = self
            .request(Method::GET, &["interactions", id, "events"], true)?
            .header("Accept", "text/event-stream")
            .header("Last-Event-ID", last_event_id.to_string())
            .build()
            .map_err(transport_error)?;
        let response = self.checked_response(request).await?;
        let done = response.status() == reqwest::StatusCode::NO_CONTENT;
        Ok(InteractionStream {
            response,
            buffer: Vec::new(),
            done,
        })
    }
}

/// Anser emits one JSON data line per revision. Comments are keepalives.
pub struct InteractionStream {
    response: reqwest::Response,
    buffer: Vec<u8>,
    done: bool,
}
impl InteractionStream {
    pub async fn next_event(&mut self) -> Result<Option<(u8, Interaction)>, Error> {
        while !self.done {
            if let Some(end) = self.buffer.windows(2).position(|v| v == b"\n\n") {
                let frame: Vec<_> = self.buffer.drain(..end + 2).collect();
                let event = std::str::from_utf8(&frame).map_err(|_| Error::InvalidResponse)?;
                let Some(data) = event.lines().find_map(|s| s.strip_prefix("data:")) else {
                    continue;
                };
                let id = event
                    .lines()
                    .find_map(|s| s.strip_prefix("id:"))
                    .and_then(|s| s.trim().parse().ok())
                    .filter(|id| matches!(id, 1 | 2))
                    .ok_or(Error::InvalidResponse)?;
                let item = serde_json::from_str(data).map_err(|_| Error::InvalidResponse)?;
                self.done = id == 2;
                return Ok(Some((id, item)));
            }
            let chunk = self
                .response
                .chunk()
                .await
                .map_err(transport_error)?
                .ok_or(Error::InvalidResponse)?;
            if self.buffer.len() + chunk.len() > 1024 * 1024 {
                return Err(Error::ResponseTooLarge);
            }
            self.buffer.extend_from_slice(&chunk);
        }
        Ok(None)
    }
}

#[cfg(test)]
#[tokio::test]
async fn sends_ask_and_resumes_the_answer_event() {
    static REPLIES: &[(&str, &str, &str)] = &[
        (
            "200 OK",
            "",
            r#"{"status":"pending","id":"q","inbox_id":2,"expires_at":9}"#,
        ),
        (
            "200 OK",
            "Content-Type: text/event-stream\r\n",
            ": tick\n\nid: 2\nevent: answered\ndata: {\"status\":\"answered\",\"id\":\"q\",\"inbox_id\":2,\"expires_at\":9,\"reply\":{\"kind\":\"form\",\"data\":{\"ok\":true}}}\n\n",
        ),
    ];
    let (url, requests) = crate::mock::serve_sequence(REPLIES).await;
    let client = Client::new(url.as_str(), "test-key").unwrap();
    let q = Question::new(
        "Deploy?",
        Controls::JsonForms(json!({"schema":{"type":"object"}})),
    );
    let item = client.ask("alice", &q, None, 0).await.unwrap();
    assert_eq!(item.status, InteractionStatus::Pending);
    let mut stream = client.interaction_events(&item.id, 1).await.unwrap();
    let (id, item) = stream.next_event().await.unwrap().unwrap();
    assert_eq!(id, 2);
    assert_eq!(item.status, InteractionStatus::Answered);
    assert!(stream.next_event().await.unwrap().is_none());
    let requests = requests.await.unwrap();
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["jsonforms"]["schema"]["type"], "object");
    assert_eq!(body["recipient"], "alice");
    assert!(
        requests[1]
            .headers
            .to_ascii_lowercase()
            .contains("last-event-id: 1")
    );
}
