//! Optional translation. Runs on a thread of its own, started only if a provider is configured, with a bounded number of
//! requests. Results carry the version of the text they were made from, so the order they come back in does not matter.

mod deepl;
mod openai;

pub use deepl::DeepL;
pub use openai::OpenAi;

use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::{Client, Response, StatusCode, Url};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::Instant;

use crate::config::{Provider, TranslateConfig};
use crate::events::{SegmentKey, SubtitleEvent};

pub type TranslateFuture<'a> =
    Pin<Box<dyn Future<Output = Result<String, TranslateError>> + Send + 'a>>;

/// A translation service. To add one, implement this and construct it in [`build`].
pub trait Translator: Send + Sync {
    fn translate<'a>(&'a self, text: &'a str) -> TranslateFuture<'a>;
}

/// Why a translation failed. Never contains the text, the key or anything the server sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslateError {
    Timeout,
    /// The key or the account was refused: trying again is useless.
    Refused(u16),
    Status(u16),
    Connection,
    BadResponse,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => write!(f, "no answer in time (translate.timeout_ms)"),
            Self::Refused(code) => write!(
                f,
                "the service refused the API key (translate.api_key_env), or its quota is used up (HTTP {code})"
            ),
            Self::Status(code) => write!(f, "the service answered HTTP {code}"),
            Self::Connection => write!(f, "cannot reach the service (translate.base_url)"),
            Self::BadResponse => write!(f, "the service sent an answer without a translation"),
        }
    }
}

impl std::error::Error for TranslateError {}

/// A version of a sentence to translate.
#[derive(Clone)]
pub struct Job {
    pub key: SegmentKey,
    pub text: String,
    pub is_final: bool,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub timeout: Duration,
    pub max_in_flight: usize,
    /// Final sentences kept waiting for a free slot. Older ones have left the screen anyway.
    pub max_waiting: usize,
    /// None: only final sentences are translated.
    pub partial_debounce: Option<Duration>,
}

impl Settings {
    pub fn new(config: &TranslateConfig, max_lines: usize) -> Self {
        Self {
            timeout: Duration::from_millis(config.timeout_ms),
            max_in_flight: config.max_in_flight.max(1),
            max_waiting: max_lines.max(1),
            partial_debounce: config
                .partials
                .then(|| Duration::from_millis(config.partial_debounce_ms)),
        }
    }
}

/// Hands sentences to the translation thread without waiting for it.
#[derive(Clone)]
pub struct TranslateSender {
    jobs: mpsc::Sender<Job>,
    partials: bool,
}

impl TranslateSender {
    pub fn submit(&self, job: Job) {
        if !job.is_final && !self.partials {
            return;
        }
        // Closed: translation is off, which has been reported.
        if let Err(mpsc::error::TrySendError::Full(_)) = self.jobs.try_send(job) {
            log::debug!("translation queue is full, a sentence stays untranslated");
        }
    }
}

/// Stops the translation thread when dropped, abandoning requests under way.
pub struct TranslateWorker {
    sender: Option<TranslateSender>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl TranslateWorker {
    pub fn spawn(
        translator: Arc<dyn Translator>,
        settings: Settings,
        on_done: impl Fn(SubtitleEvent) + Send + 'static,
    ) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("cannot start the translation runtime")?;
        let (jobs, queue) = mpsc::channel(32);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let partials = settings.partial_debounce.is_some();
        let thread = std::thread::Builder::new()
            .name("airsub-translate".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        _ = stopped => {}
                        () = run(queue, translator, settings, on_done) => {}
                    }
                });
                // Not waiting for a name lookup that hangs.
                runtime.shutdown_background();
            })
            .context("cannot start the translation thread")?;
        Ok(Self {
            sender: Some(TranslateSender { jobs, partials }),
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn sender(&self) -> Option<TranslateSender> {
        self.sender.clone()
    }
}

impl Drop for TranslateWorker {
    fn drop(&mut self) {
        self.sender.take();
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The configured translator, or None if translation is off. `env` looks up environment variables.
///
/// The variables that the official services use by convention are read for exactly those services. Any other server gets
/// a key only if `api_key_env` says which.
pub fn build(
    config: &TranslateConfig,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Arc<dyn Translator>>> {
    let (default_url, default_key_env, official) = match config.provider {
        Provider::None => return Ok(None),
        Provider::OpenAi => (
            "https://api.openai.com/v1",
            Some("OPENAI_API_KEY"),
            openai::OFFICIAL,
        ),
        Provider::Ollama => ("http://127.0.0.1:11434/v1", None, &[][..]),
        Provider::DeepL => ("", Some("DEEPL_API_KEY"), deepl::OFFICIAL),
    };
    let base_url = config.base_url.trim();
    let is_official = base_url.is_empty() || has_origin(base_url, official);
    let key_env = match config.api_key_env.trim() {
        "" if is_official => default_key_env,
        "" if config.provider == Provider::DeepL => bail!(
            "translate.base_url is not DeepL's own address, so DEEPL_API_KEY is not sent there: set \
             translate.api_key_env to the name of the environment variable with the key for it"
        ),
        "" => None,
        name => Some(name),
    };
    let key = match key_env {
        None => None,
        Some(name) => {
            let key = env(name).map(|k| k.trim().to_string());
            let key = key.filter(|k| !k.is_empty()).with_context(|| {
                format!(
                    "translation needs an API key: set the environment variable {name} (translate.api_key_env)"
                )
            })?;
            Some(key)
        }
    };
    let base = match base_url {
        "" if config.provider == Provider::DeepL => {
            deepl::default_url(key.as_deref().unwrap_or_default())
        }
        "" => default_url,
        url => url,
    };
    let base = check_url(base, key.is_some())?;
    let client = http_client(&base)?;
    Ok(Some(match config.provider {
        Provider::DeepL => Arc::new(DeepL::new(client, &base, config, key.as_deref())?),
        _ => Arc::new(OpenAi::new(client, &base, config, key.as_deref())?),
    }))
}

/// Whether scheme, host and port of `url` are those of one of `origins`.
fn has_origin(url: &str, origins: &[&str]) -> bool {
    Url::parse(url).is_ok_and(|url| origins.contains(&url.origin().ascii_serialization().as_str()))
}

fn is_loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn check_url(url: &str, has_key: bool) -> Result<Url> {
    // The value itself is not repeated in the messages: it could hold a password.
    let Ok(url) = Url::parse(url) else {
        bail!("translate.base_url is not a valid URL");
    };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("translate.base_url must start with http:// or https://");
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
        bail!(
            "translate.base_url must not contain credentials or a query: put the key in an environment variable"
        );
    }
    if has_key && url.scheme() == "http" && !is_loopback(&url) {
        bail!("translate.base_url would send the API key unencrypted: use https://");
    }
    Ok(url)
}

fn http_client(base: &Url) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent("airsub")
        // A redirect would send the text to a server nobody configured.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5));
    if is_loopback(base) {
        builder = builder.no_proxy();
    }
    builder.build().context("cannot set up HTTP")
}

/// `base` with `path` added to its own path.
fn endpoint(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(&format!("{}/{path}", base.path().trim_end_matches('/')));
    url
}

/// An `Authorization` header that HTTP libraries do not print.
fn authorization(scheme: &str, key: &str) -> Result<reqwest::header::HeaderValue> {
    let mut value = reqwest::header::HeaderValue::from_str(&format!("{scheme} {key}"))
        .map_err(|_| anyhow::anyhow!("the API key has characters that a key cannot have"))?;
    value.set_sensitive(true);
    Ok(value)
}

/// Longest answer that is read.
const MAX_RESPONSE: usize = 256 * 1024;

/// Sends a request and reads its JSON answer.
async fn fetch<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T, TranslateError> {
    let failed = |e: reqwest::Error| {
        if e.is_timeout() {
            TranslateError::Timeout
        } else {
            TranslateError::Connection
        }
    };
    let mut response: Response = request.send().await.map_err(failed)?;
    match response.status() {
        s if s.is_success() => {}
        // 456 is DeepL's "quota exceeded".
        s if matches!(
            s,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::PAYMENT_REQUIRED
        ) || s.as_u16() == 456 =>
        {
            return Err(TranslateError::Refused(s.as_u16()));
        }
        s => return Err(TranslateError::Status(s.as_u16())),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_RESPONSE {
            return Err(TranslateError::BadResponse);
        }
    }
    serde_json::from_slice(&body).map_err(|_| TranslateError::BadResponse)
}

/// One line of reasonable length.
fn clean(text: &str) -> Result<String, TranslateError> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return Err(TranslateError::BadResponse);
    }
    Ok(line.chars().take(2000).collect())
}

type Done = (Job, Result<String, TranslateError>);

/// Translates jobs until the queue closes, or until the service refuses the key or the account. That turns translation off
/// for good: nothing that waits is sent, requests under way are dropped, and the closed queue takes no more.
///
/// Final sentences go out at once, `max_in_flight` at a time. Of the sentence being spoken, only the newest text is of
/// interest: it goes out when it has been still for the debounce time, and an edit cancels the request for the old text.
pub async fn run(
    mut jobs: mpsc::Receiver<Job>,
    translator: Arc<dyn Translator>,
    settings: Settings,
    on_done: impl Fn(SubtitleEvent),
) {
    let mut waiting: VecDeque<Job> = VecDeque::new();
    let mut still: Option<(Job, Instant)> = None;
    let mut partial_request: Option<(SegmentKey, AbortHandle)> = None;
    let mut requests: JoinSet<Done> = JoinSet::new();
    let mut finals_running = 0;
    let mut last_error: Option<TranslateError> = None;

    let start = |requests: &mut JoinSet<Done>, job: Job| {
        let (translator, timeout) = (translator.clone(), settings.timeout);
        requests.spawn(async move {
            let result = tokio::time::timeout(timeout, translator.translate(&job.text)).await;
            (job, result.unwrap_or(Err(TranslateError::Timeout)))
        })
    };

    loop {
        while finals_running < settings.max_in_flight
            && let Some(job) = waiting.pop_front()
        {
            finals_running += 1;
            start(&mut requests, job);
        }
        let due = still.as_ref().map(|(_, at)| *at);
        tokio::select! {
            // Results first: a refusal has to be seen before anything else is sent.
            biased;
            Some(done) = requests.join_next() => {
                let (job, result) = match done {
                    Ok(done) => done,
                    // Only requests for partials are cancelled, and those are not counted.
                    Err(e) if e.is_cancelled() => continue,
                    Err(_) => {
                        log::error!("a translation request crashed; translation is off");
                        return;
                    }
                };
                if job.is_final {
                    finals_running -= 1;
                } else if partial_request.as_ref().is_some_and(|(key, _)| *key == job.key) {
                    partial_request = None;
                }
                match result {
                    Ok(text) => {
                        last_error = None;
                        on_done(SubtitleEvent::Translation { key: job.key, text });
                    }
                    Err(e @ TranslateError::Refused(_)) => {
                        log::warn!("translation failed: {e}; translation is off");
                        return; // dropping `requests` cancels them
                    }
                    Err(e) => {
                        // Once per kind of trouble, not once per sentence.
                        if last_error.as_ref() != Some(&e) {
                            log::warn!("translation failed: {e}");
                        }
                        last_error = Some(e);
                    }
                }
            }
            job = jobs.recv() => {
                let Some(job) = job else { return };
                // Whatever this is, it is newer than the partial being looked after.
                still = None;
                if let Some((_, request)) = partial_request.take() {
                    request.abort();
                }
                if job.text.is_empty() {
                    continue;
                }
                if job.is_final {
                    waiting.push_back(job);
                    if waiting.len() > settings.max_waiting {
                        waiting.pop_front();
                    }
                } else if let Some(debounce) = settings.partial_debounce {
                    still = Some((job, Instant::now() + debounce));
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                if let Some((job, _)) = still.take() {
                    let key = job.key;
                    partial_request = Some((key, start(&mut requests, job)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Log = Arc<Mutex<Vec<String>>>;

    /// `text` names what happens: "slow:N" answers after N ms, "fail:N" with HTTP N. Requests that ended are logged.
    struct Fake {
        started: Log,
        finished: Log,
    }

    impl Translator for Fake {
        fn translate<'a>(&'a self, text: &'a str) -> TranslateFuture<'a> {
            Box::pin(async move {
                self.started.lock().unwrap().push(text.into());
                let arg = |p: &str| {
                    text.split_whitespace()
                        .find_map(|w| w.strip_prefix(p)?.parse::<u64>().ok())
                };
                if let Some(ms) = arg("slow:") {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                self.finished.lock().unwrap().push(text.into());
                match arg("fail:") {
                    Some(403) => Err(TranslateError::Refused(403)),
                    Some(code) => Err(TranslateError::Status(code as u16)),
                    None => Ok(format!("<{text}>")),
                }
            })
        }
    }

    struct Harness {
        jobs: mpsc::Sender<Job>,
        started: Log,
        finished: Log,
        done: Log,
        rev: u64,
    }

    impl Harness {
        fn new(max_in_flight: usize, partial_debounce: Option<u64>) -> Self {
            let (jobs, queue) = mpsc::channel(32);
            let (started, finished, done) = (Log::default(), Log::default(), Log::default());
            let fake = Arc::new(Fake {
                started: started.clone(),
                finished: finished.clone(),
            });
            let settings = Settings {
                timeout: Duration::from_secs(1),
                max_in_flight,
                max_waiting: 2,
                partial_debounce: partial_debounce.map(Duration::from_millis),
            };
            let out = done.clone();
            tokio::spawn(run(queue, fake, settings, move |e| {
                let SubtitleEvent::Translation { key, text } = e else {
                    unreachable!()
                };
                out.lock().unwrap().push(format!("{}{text}", key.id));
            }));
            Self {
                jobs,
                started,
                finished,
                done,
                rev: 0,
            }
        }

        async fn send(&mut self, id: u64, text: &str, is_final: bool) {
            self.rev += 1;
            let key = SegmentKey { id, rev: self.rev };
            let text = text.into();
            let job = Job {
                key,
                text,
                is_final,
            };
            let _ = self.jobs.send(job).await; // Err: translation is off
        }

        async fn after(&self, ms: u64) -> Vec<String> {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            self.done.lock().unwrap().clone()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn answers_may_overtake_each_other_and_keep_their_key() {
        let mut h = Harness::new(2, None);
        h.send(0, "slow:300", true).await;
        h.send(1, "slow:100", true).await;
        assert_eq!(h.after(500).await, ["1<slow:100>", "0<slow:300>"]);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_work_is_bounded_and_the_oldest_goes() {
        let mut h = Harness::new(1, None);
        for id in 0..6 {
            h.send(id, "slow:100", true).await;
        }
        let done = h.after(5000).await;
        assert_eq!(done, ["0<slow:100>", "4<slow:100>", "5<slow:100>"]);
    }

    #[tokio::test(start_paused = true)]
    async fn timeouts_and_failures_do_not_stop_the_rest() {
        let mut h = Harness::new(1, None);
        h.send(0, "slow:60000", true).await;
        h.send(1, "fail:500", true).await;
        assert_eq!(h.after(1100).await, [""; 0]);
        h.send(2, "ok", true).await;
        assert_eq!(h.after(10).await, ["2<ok>"]);
        assert_eq!(*h.finished.lock().unwrap(), ["fail:500", "ok"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_key_ends_the_requests() {
        let mut h = Harness::new(1, None);
        h.send(0, "fail:403", true).await;
        assert_eq!(h.after(10).await, [""; 0]);
        h.send(1, "never", true).await;
        assert_eq!(h.after(1000).await, [""; 0]);
        assert_eq!(*h.started.lock().unwrap(), ["fail:403"]);
        assert!(h.jobs.is_closed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_drops_what_waits_and_what_is_under_way() {
        let mut h = Harness::new(2, None);
        h.send(0, "slow:50 fail:403", true).await;
        h.send(1, "slow:100", true).await; // would succeed after the refusal
        h.send(2, "waiting", true).await;
        h.send(3, "waiting, too", true).await;
        assert_eq!(h.after(40).await, [""; 0]);
        h.after(20).await;
        h.send(4, "late", true).await;
        assert_eq!(h.after(5000).await, [""; 0]);
        assert_eq!(*h.started.lock().unwrap(), ["slow:50 fail:403", "slow:100"]);
        assert_eq!(*h.finished.lock().unwrap(), ["slow:50 fail:403"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_success_at_the_same_moment_does_not_undo_a_refusal() {
        for texts in [
            ["slow:50", "slow:50 fail:403"],
            ["slow:50 fail:403", "slow:50"],
        ] {
            let mut h = Harness::new(2, None);
            h.send(0, texts[0], true).await;
            h.send(1, texts[1], true).await;
            h.send(2, "next", true).await;
            h.after(1000).await;
            h.send(3, "later", true).await;
            h.after(1000).await;
            assert_eq!(*h.started.lock().unwrap(), texts);
            assert!(h.jobs.is_closed());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_cancels_partials() {
        let mut h = Harness::new(1, Some(50));
        h.send(0, "slow:20 fail:403", true).await;
        h.send(1, "partial", false).await;
        assert_eq!(h.after(1000).await, [""; 0]);
        assert_eq!(*h.started.lock().unwrap(), ["slow:20 fail:403"]);
    }

    #[tokio::test(start_paused = true)]
    async fn partials_wait_until_the_text_is_still() {
        let mut h = Harness::new(1, Some(200));
        for text in ["a", "a b", "a b c"] {
            h.send(0, text, false).await;
            h.after(100).await;
        }
        assert_eq!(h.after(200).await, ["0<a b c>"]);
        assert_eq!(*h.started.lock().unwrap(), ["a b c"]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_edit_cancels_the_request_for_the_old_text() {
        let mut h = Harness::new(1, Some(50));
        h.send(0, "slow:500 old", false).await;
        h.after(100).await;
        assert_eq!(*h.started.lock().unwrap(), ["slow:500 old"]);
        h.send(0, "new.", true).await;
        assert_eq!(h.after(2000).await, ["0<new.>"]);
        assert_eq!(*h.finished.lock().unwrap(), ["new."]);
        // A cleared partial cancels as well, and is not translated itself.
        h.send(1, "x", false).await;
        h.send(1, "", false).await;
        assert_eq!(h.after(2000).await, ["0<new.>"]);
    }

    #[test]
    fn submitting_never_blocks_and_skips_partials_when_off() {
        let (jobs, mut queue) = mpsc::channel(1);
        let sender = TranslateSender {
            jobs,
            partials: false,
        };
        let job = |is_final| Job {
            key: SegmentKey { id: 0, rev: 1 },
            text: "t".into(),
            is_final,
        };
        sender.submit(job(false));
        assert!(queue.try_recv().is_err());
        sender.submit(job(true));
        sender.submit(job(true)); // full: dropped
        assert!(queue.try_recv().is_ok());
        assert!(queue.try_recv().is_err());
        drop(queue);
        sender.submit(job(true)); // translation is off
    }

    fn built(text: &str, env: &[(&str, &str)]) -> Result<bool, String> {
        let config = crate::config::Config::parse(text).unwrap().translate;
        let find = |name: &str| {
            let found = env.iter().find(|(n, _)| *n == name);
            found.map(|(_, v)| v.to_string())
        };
        build(&config, find)
            .map(|t| t.is_some())
            .map_err(|e| format!("{e:#}"))
    }

    #[test]
    fn keys_come_from_the_environment_only() {
        assert_eq!(built("", &[]), Ok(false));
        let deepl = "[translate]\nprovider = \"deepl\"";
        assert!(built(deepl, &[]).unwrap_err().contains("DEEPL_API_KEY"));
        assert!(built(deepl, &[("DEEPL_API_KEY", " ")]).is_err());
        assert_eq!(built(deepl, &[("DEEPL_API_KEY", "k:fx")]), Ok(true));
        let openai = "[translate]\nprovider = \"openai\"\nmodel = \"m\"";
        assert!(built(openai, &[]).unwrap_err().contains("OPENAI_API_KEY"));
        assert_eq!(built(openai, &[("OPENAI_API_KEY", "k")]), Ok(true));
        let own = format!("{openai}\nbase_url = \"http://127.0.0.1:8000/v1\"");
        assert_eq!(built(&own, &[]), Ok(true));
        let named = format!("{own}\napi_key_env = \"MY_KEY\"");
        assert!(built(&named, &[]).unwrap_err().contains("MY_KEY"));
        let ollama = "[translate]\nprovider = \"ollama\"\nmodel = \"m\"";
        assert_eq!(built(ollama, &[]), Ok(true));
    }

    /// The variables that building a translator for `base_url` reads.
    fn read_for(provider: &str, base_url: &str, key_env: &str) -> (Vec<String>, bool) {
        let text = format!(
            "[translate]\nprovider = \"{provider}\"\nmodel = \"m\"\nbase_url = \"{base_url}\"\napi_key_env = \"{key_env}\""
        );
        let config = crate::config::Config::parse(&text).unwrap().translate;
        let read = Mutex::new(Vec::new());
        let result = build(&config, |name| {
            read.lock().unwrap().push(name.to_string());
            Some("k".into())
        });
        (read.into_inner().unwrap(), result.is_ok())
    }

    #[test]
    fn official_keys_are_read_for_official_services_only() {
        for (provider, url, name) in [
            ("openai", "", "OPENAI_API_KEY"),
            ("openai", "https://api.openai.com/v1", "OPENAI_API_KEY"),
            ("openai", "https://API.openai.com:443/v1/", "OPENAI_API_KEY"),
            ("deepl", "", "DEEPL_API_KEY"),
            ("deepl", "https://api.deepl.com", "DEEPL_API_KEY"),
            ("deepl", "https://api-free.deepl.com/", "DEEPL_API_KEY"),
        ] {
            let expected = (vec![name.to_string()], true);
            assert_eq!(read_for(provider, url, ""), expected, "{url}");
        }
        for url in [
            "https://example.com/v1",
            "https://api.openai.com.example.com/v1",
            "https://example.com/api.openai.com/v1",
            "https://api.openai.com:8443/v1",
            "http://api.openai.com/v1",
            "https://api.deepl.com/v1",
            "http://127.0.0.1:8000/v1",
        ] {
            assert_eq!(read_for("openai", url, ""), (vec![], true), "{url}");
            let named = (
                vec!["MY_KEY".to_string()],
                url != "http://api.openai.com/v1",
            );
            assert_eq!(read_for("openai", url, "MY_KEY"), named, "{url}");
        }
        for url in [
            "https://example.com",
            "https://api.deepl.com.example.com",
            "https://api.deepl.com:8443",
            "http://api.deepl.com",
            "https://api.openai.com",
        ] {
            assert_eq!(read_for("deepl", url, ""), (vec![], false), "{url}");
        }
        let named = (vec!["MY_KEY".to_string()], true);
        assert_eq!(read_for("deepl", "https://example.com", "MY_KEY"), named);
        assert_eq!(read_for("ollama", "", ""), (vec![], true));
        let deepl = "[translate]\nprovider = \"deepl\"\nbase_url = \"https://example.com\"";
        assert!(built(deepl, &[]).unwrap_err().contains("api_key_env"));
    }

    #[test]
    fn urls_that_would_leak_are_refused_without_repeating_them() {
        assert!(check_url("http://localhost:1/v1", true).is_ok());
        assert!(check_url("http://[::1]:1/v1", true).is_ok());
        assert!(check_url("http://192.168.0.2/v1", false).is_ok());
        for (url, key) in [
            ("http://example.com/v1", true),
            ("https://user:hunter2@example.com", false),
            ("https://example.com/?key=hunter2", false),
            ("ftp://example.com", false),
            ("hunter2", false),
        ] {
            let error = check_url(url, key).unwrap_err().to_string();
            assert!(!error.contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn endpoints_keep_the_base_path() {
        for base in ["https://h/v1", "https://h/v1/"] {
            let url = endpoint(&Url::parse(base).unwrap(), "chat/completions");
            assert_eq!(url.as_str(), "https://h/v1/chat/completions");
        }
    }
}
