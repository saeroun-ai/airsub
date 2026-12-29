//! Recognizer events to translated subtitles, through real HTTP to a server on this machine.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airsub::asr::AsrEvent;
use airsub::config::Config;
use airsub::events::{AppEvent, Mailbox};
use airsub::pipeline::Pipeline;
use airsub::subtitle::SubtitleState;
use airsub::translate::{self, Settings, TranslateWorker};
use serde_json::{Value, json};

/// Head and JSON body of a request.
type Request = (String, Value);

struct Server {
    url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

/// Answers every request with what `answer` makes of its body: a status, a delay and a body.
fn serve(answer: impl Fn(&Value) -> (u16, u64, String) + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
    let (seen, answer) = (requests.clone(), Arc::new(answer));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (seen, answer) = (seen.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                while let Some((head, body)) = read_request(&mut stream) {
                    let (status, delay, text) = answer(&body);
                    seen.lock().unwrap().push((head, body));
                    std::thread::sleep(Duration::from_millis(delay));
                    let length = text.len();
                    let sent = write!(
                        stream,
                        "HTTP/1.1 {status} X\r\ncontent-length: {length}\r\nlocation: /elsewhere\r\n\r\n{text}"
                    );
                    if sent.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Server { url, requests }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let length = head
        .lines()
        .find_map(|l| {
            l.to_lowercase()
                .strip_prefix("content-length: ")?
                .parse()
                .ok()
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    Some((head, serde_json::from_slice(&body).unwrap()))
}

struct App {
    pipeline: Pipeline,
    mailbox: Arc<Mailbox>,
    state: SubtitleState,
    _worker: TranslateWorker,
}

fn start(translate: &str) -> App {
    let config = Config::parse(&format!("[translate]\n{translate}")).unwrap();
    // Everyone has the official variables set, and no server here may get them.
    let key = |name: &str| match name {
        "TEST_KEY" => Some("s3cret".to_string()),
        "OPENAI_API_KEY" | "DEEPL_API_KEY" => Some("official".to_string()),
        _ => None,
    };
    let translator = translate::build(&config.translate, key).unwrap().unwrap();
    let mailbox = Arc::new(Mailbox::default());
    let ui = mailbox.clone();
    let settings = Settings::new(&config.translate, config.overlay.max_lines);
    let worker = TranslateWorker::spawn(translator, settings, move |event| {
        ui.post(AppEvent::Subtitle(event));
    })
    .unwrap();
    App {
        pipeline: Pipeline::new(mailbox.clone(), worker.sender()),
        mailbox,
        state: SubtitleState::new(2, Duration::from_secs(60), Duration::ZERO),
        _worker: worker,
    }
}

impl App {
    /// Takes the mail until `done` or, at the latest, for `time`.
    fn update(&mut self, time: Duration, done: impl Fn(&[(&str, Option<&str>)]) -> bool) {
        let until = Instant::now() + time;
        loop {
            for event in self.mailbox.drain() {
                let AppEvent::Subtitle(event) = event else {
                    panic!("unexpected event");
                };
                self.state.apply(event, Instant::now());
            }
            if done(&self.lines()) || Instant::now() > until {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn lines(&self) -> Vec<(&str, Option<&str>)> {
        self.state
            .lines()
            .iter()
            .map(|l| (l.source.as_str(), l.translation.as_deref()))
            .collect()
    }

    fn say(&mut self, text: &str) {
        self.pipeline.on_asr(AsrEvent::Final(text.into()));
    }
}

const LONG: Duration = Duration::from_secs(10);

fn chat(text: &str) -> String {
    json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] }).to_string()
}

#[test]
fn openai_compatible_answers_pair_up_even_out_of_order() {
    let server = serve(|body| {
        let text = body["messages"][1]["content"].as_str().unwrap();
        let delay = if text == "하나." { 300 } else { 0 };
        (200, delay, chat(&format!("<think>…</think>\n[{text}]\n")))
    });
    let mut app = start(&format!(
        "provider = \"openai\"\nmodel = \"test-model\"\napi_key_env = \"TEST_KEY\"\nbase_url = \"{}/v1/\"",
        server.url
    ));
    app.pipeline.on_asr(AsrEvent::Partial("하".into()));
    app.say("하나.");
    app.say("둘.");
    app.update(LONG, |l| l.len() == 2 && l[1].1.is_some());
    // The transcript was there at once, and the second translation did not wait for the first.
    assert_eq!(app.lines(), [("하나.", None), ("둘.", Some("[둘.]"))]);
    app.update(LONG, |l| l.iter().all(|l| l.1.is_some()));
    assert_eq!(
        app.lines(),
        [("하나.", Some("[하나.]")), ("둘.", Some("[둘.]"))]
    );

    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2, "partials are not sent by default");
    for (head, body) in requests.iter() {
        assert!(
            head.starts_with("POST /v1/chat/completions HTTP/1.1"),
            "{head}"
        );
        assert!(head.contains("authorization: Bearer s3cret"), "{head}");
        assert_eq!(body["model"], "test-model");
    }
}

#[test]
fn ollama_needs_no_key_and_translates_still_partials() {
    let server = serve(|body| {
        let text = body["messages"][1]["content"].as_str().unwrap();
        (200, 0, chat(&text.to_uppercase()))
    });
    let mut app = start(&format!(
        "provider = \"ollama\"\nmodel = \"m\"\npartials = true\npartial_debounce_ms = 100\nbase_url = \"{}/v1\"",
        server.url
    ));
    for text in ["so", "so far", "so far so"] {
        app.pipeline.on_asr(AsrEvent::Partial(text.into()));
    }
    app.update(LONG, |l| l.iter().any(|l| l.1.is_some()));
    assert_eq!(app.lines(), [("so far so", Some("SO FAR SO"))]);
    app.say("So far so good.");
    app.update(LONG, |l| l.iter().any(|l| l.1 == Some("SO FAR SO GOOD.")));
    assert_eq!(app.lines(), [("So far so good.", Some("SO FAR SO GOOD."))]);
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|(head, _)| !head.contains("authorization"))
    );
}

#[test]
fn deepl_request_and_answer() {
    let server = serve(|body| {
        assert_eq!(
            *body,
            json!({ "text": ["안녕."], "target_lang": "EN-US", "source_lang": "KO" })
        );
        let translation = json!({ "detected_source_language": "KO", "text": "Hi." });
        (200, 0, json!({ "translations": [translation] }).to_string())
    });
    let mut app = start(&format!(
        "provider = \"deepl\"\nsource = \"ko\"\napi_key_env = \"TEST_KEY\"\nbase_url = \"{}\"",
        server.url
    ));
    app.say("안녕.");
    app.update(LONG, |l| l.iter().any(|l| l.1.is_some()));
    assert_eq!(app.lines(), [("안녕.", Some("Hi."))]);
    let requests = server.requests.lock().unwrap();
    let head = &requests[0].0;
    assert!(head.starts_with("POST /v2/translate HTTP/1.1"), "{head}");
    assert!(
        head.contains("authorization: DeepL-Auth-Key s3cret"),
        "{head}"
    );
}

#[test]
fn failures_leave_the_transcript_alone_and_later_sentences_work() {
    let server = serve(
        |body| match body["messages"][1]["content"].as_str().unwrap() {
            "late" => (200, 600, chat("too late")),
            "error" => (500, 0, "s3cret details".into()),
            "redirect" => (307, 0, String::new()),
            "garbage" => (200, 0, "<html>".into()),
            "empty" => (200, 0, chat(" \n ")),
            "none" => (200, 0, json!({ "choices": [] }).to_string()),
            "huge" => (200, 0, chat(&"x".repeat(300_000))),
            _ => (200, 0, chat("fine")),
        },
    );
    let mut app = start(&format!(
        "provider = \"ollama\"\nmodel = \"m\"\ntimeout_ms = 200\nbase_url = \"{}\"",
        server.url
    ));
    for bad in [
        "late", "error", "redirect", "garbage", "empty", "none", "huge",
    ] {
        app.say(bad);
        app.say("ok");
        app.update(LONG, |l| l.last().is_some_and(|l| l.1.is_some()));
        assert_eq!(app.lines(), [(bad, None), ("ok", Some("fine"))]);
    }
    // The answer that came after the timeout does not show up later, either.
    app.update(Duration::from_millis(700), |_| false);
    assert_eq!(app.lines(), [("huge", None), ("ok", Some("fine"))]);
    // Redirects were not followed.
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|(head, _)| !head.contains("/elsewhere"))
    );
}

#[test]
fn compatible_servers_do_not_get_the_official_key() {
    let server = serve(|_| (200, 0, chat("Hi.")));
    let mut app = start(&format!(
        "provider = \"openai\"\nmodel = \"m\"\nbase_url = \"{}/v1\"",
        server.url
    ));
    app.say("안녕.");
    app.update(LONG, |l| l.iter().any(|l| l.1.is_some()));
    assert_eq!(app.lines(), [("안녕.", Some("Hi."))]);
    let requests = server.requests.lock().unwrap();
    let head = requests[0].0.to_lowercase();
    assert!(
        !head.contains("authorization") && !head.contains("official"),
        "{head}"
    );
}

#[test]
fn a_refusal_turns_translation_off_and_the_transcript_goes_on() {
    let server = serve(
        |body| match body["messages"][1]["content"].as_str().unwrap() {
            "refused" => (401, 100, String::new()),
            _ => (200, 300, chat("too late")),
        },
    );
    let mut app = start(&format!(
        "provider = \"openai\"\nmodel = \"m\"\nmax_in_flight = 2\nbase_url = \"{}\"",
        server.url
    ));
    app.say("refused");
    app.say("under way");
    app.say("waiting");
    app.update(Duration::from_millis(600), |_| false);
    app.say("after");
    app.update(Duration::from_millis(300), |_| false);
    assert_eq!(app.lines(), [("waiting", None), ("after", None)]);
    assert!(server.requests.lock().unwrap().len() <= 2);
}

#[test]
fn stopping_does_not_wait_for_requests() {
    let server = serve(|_| (200, 5000, chat("x")));
    let mut app = start(&format!(
        "provider = \"ollama\"\nmodel = \"m\"\nbase_url = \"{}\"",
        server.url
    ));
    app.say("hello");
    let asked = Instant::now();
    while server.requests.lock().unwrap().is_empty() {
        assert!(asked.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopping = Instant::now();
    drop(app);
    assert!(stopping.elapsed() < Duration::from_secs(1));
}
