//! `airsub models`: shows and downloads models. This and the configured translator are all that ever uses the network.
//!
//! Every file comes from one fixed commit and is checked against what that commit is known to contain before it gets its
//! name. Names and addresses are made of the constants below only, never of what the user typed.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use flate2::write::GzDecoder;
use reqwest::{Client, StatusCode};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::sync::Notify;

use crate::config::Config;
use crate::paths::{self, Kind, Layout, UNFINISHED, is_present};

/// The models of tinyasr 0.1.0.
const SOURCE: &str = "https://raw.githubusercontent.com/saeroun-ai/tinyasr/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models";

/// No model is anywhere near this large when unpacked.
const MAX_UNPACKED: u64 = 512 * 1024 * 1024;

/// A published file, `{name}.gz` at the source.
struct Published {
    name: &'static str,
    /// Size and Git blob id of the compressed file.
    size: u64,
    blob: &'static str,
    /// SHA-256 of the unpacked file, where it is known.
    sha256: Option<&'static str>,
}

const fn file(name: &'static str, size: u64, blob: &'static str) -> Published {
    Published {
        name,
        size,
        blob,
        sha256: None,
    }
}

const fn checked(
    name: &'static str,
    size: u64,
    blob: &'static str,
    sha256: &'static str,
) -> Published {
    Published {
        name,
        size,
        blob,
        sha256: Some(sha256),
    }
}

const VAD: Published = checked(
    "silero_vad.onnx",
    1936861,
    "a7c248644718ed29544de783889463a292995045",
    "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
);

#[rustfmt::skip]
const ASR: &[Published] = &[
    file("am.tzf", 36730123, "16a7dd25be899759c681947841406842d7687f32"),
    file("ar.tzf", 31288207, "e5b5af55e1ffcb6a8810ac80c3f84070c519e02d"),
    file("be.tzf", 36771925, "4511fad2161cfce94c09f848f9a7ce9930f0c2af"),
    file("bg-sr-hr-bs-sl-mk.tzf", 36792926, "b9ac452fb4267758da0232cb4420d6fa2fa7e804"),
    file("bn.tzf", 35834382, "ee34ebaeaf5d2688142e9a1fb9daab21744f19a0"),
    file("el.tzf", 35845004, "5818dac493899ecc51719473660717419e3ff072"),
    checked("en-es-it-pt.tzf", 32201841, "fa7fd4dd5521159511303a93b307cef17dfbd7b7",
        "93d31b5893148bc52012611ad0075fd84d1b51eee5b32bac8fca39fa1c8afdf3"),
    file("en-fa.tzf", 30111631, "7e05ada18689b74815f301c02157c898bbd855a5"),
    file("en-km.tzf", 30127841, "d27d2c9df9ecf6fdb60a7a4f5a08e22a402c2264"),
    file("en-ru-uk.tzf", 33400935, "b3c9fc7d8f0270eaeae847dfb85d43e81450308f"),
    file("fa.tzf", 35815700, "548616f1c77cf1bc24e23b851b1d4f83310f2871"),
    file("fr-de.tzf", 32274593, "12ade73014b8d33d2b7b12fa23b8e8fd5e9180e0"),
    file("gu-bn-pa-si-or-as.tzf", 38290793, "55dd275c1bdfaf5ed1d01f5681bac8d145a0c1f2"),
    file("he.tzf", 37799563, "31950e1a4d12af7f8964f91aefaf7d0b8449eb45"),
    file("hi-mr-ur.tzf", 31845599, "27176a4e7ca0cb5f1b4fe709a5c60c257c372aeb"),
    file("hu-fi-et.tzf", 37774766, "06470ed242f8447ce4fbd9ff5474ab6a1bc18161"),
    file("id-ms.tzf", 31307751, "e62b09365ba24bfeb475a8704dd6c37104669bf6"),
    checked("ja.tzf", 38764152, "72c82e4d2acc91d8a00adabec8f50d2e7c1266e4",
        "a26b9d0a81371d26fd8bb53feff6488051496d9843da86a74f5838dc560b6da8"),
    file("ka-hy.tzf", 36813389, "912d07579523bce90740b97f6c34507873ecd3dd"),
    file("kk-ky.tzf", 37766871, "2c7ee4f5d434a94861f4b47bc2fa406a59605ee1"),
    checked("ko.tzf", 37771646, "f9bdfb76ffc02fc10a2ae16b1b759f62f5679b08",
        "e35c44fd5da9f41daed7a7a2f18ef5cf3c00946a828de698258a28dce367dc4b"),
    file("ku.tzf", 36787172, "de6b8d4792a4e1aaaba0ccf8cc228ff0fa72f65a"),
    file("lt-lv.tzf", 36807639, "86b59bf69fd4cba0d93dbf651f8c6f20320f57d8"),
    file("mn.tzf", 36715471, "a41a44c3da359041fa0ba9e0a9220cd4bd11a799"),
    file("my.tzf", 35838550, "43675ed1906ef782fd3e6638925d9512b7a50d9a"),
    file("nl-sv-no-da-is-af.tzf", 38278216, "3899856af968762647f00c6d296a93497e87b93b"),
    file("pl-cs-sk.tzf", 31813790, "793fdfaa21522e330f0e2d62b8bd8154be4d40df"),
    file("ro-sq.tzf", 36809390, "46092b338d97dc2892daa5025f33ea5ce5cccf6c"),
    file("ta-te-kn-ml.tzf", 38749394, "023013fca051f4992c716fc187a42eb3ffd15deb"),
    file("tg.tzf", 36742404, "4890e8659d226ac50c34392eb592f522c1387aa7"),
    file("th-lo.tzf", 36804890, "63c26a1290c918b402e7cb198f3a9e934bc73ff5"),
    file("tk.tzf", 36778359, "4747052681da3087fc354083ac8924fad98e2e24"),
    file("tr-az.tzf", 31313514, "1aaa2c366bd33dc6d269f126d5704a2b4aecc2c7"),
    file("tt-ba.tzf", 37754690, "a1416247f9cfb009222f5ae4fe6ee2463b132fdb"),
    file("uz.tzf", 34192850, "c401f86636f691edb358866ac1deafed68cc812f"),
    file("vi.tzf", 36794081, "eeb9ddeb0ea627bf6e808eb1381d3c5a2d6fd790"),
    file("yue.tzf", 39728127, "072482a3ba57013df0d1028769ff7af8dfa1e42d"),
    file("zh.tzf", 37248441, "ba43ae0609a817720c61a403bf7f7dd3039740b4"),
];

impl Published {
    fn stem(&self) -> &'static str {
        self.name.split('.').next().unwrap_or(self.name)
    }
}

/// The model called `wanted`, or else the only one with that language. English is in several: there it is the one with
/// the other widespread languages.
fn find(wanted: &str) -> Result<&'static Published> {
    let name = wanted.trim().to_ascii_lowercase();
    let name = name.strip_suffix(".tzf").unwrap_or(&name);
    let name = if name == "en" { "en-es-it-pt" } else { name };
    if let Some(model) = ASR.iter().find(|m| m.stem() == name) {
        return Ok(model);
    }
    let mut with_language = ASR
        .iter()
        .filter(|m| m.stem().split('-').any(|l| l == name));
    if let (Some(model), None) = (with_language.next(), with_language.next()) {
        return Ok(model);
    }
    let names: Vec<_> = ASR.iter().map(Published::stem).collect();
    bail!(
        "there is no model {wanted:?} to download; there are: {}",
        names.join(", ")
    )
}

/// What to call the model at `path` in `airsub models download`, going by its file name.
pub fn published_name(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?;
    ASR.iter().find(|m| name == m.name).map(Published::stem)
}

/// Describes what is installed and what the settings select. Offline.
pub fn list(layout: &Layout, config: Option<&Path>) -> Result<String> {
    let mut out = String::new();
    for (title, kind) in [("Recognition", Kind::Asr), ("Voice detection", Kind::Vad)] {
        let dir = layout.models(kind);
        writeln!(out, "{title} models in {}", dir.display())?;
        let files = files_in(&dir)?;
        if files.is_empty() {
            writeln!(out, "  none; `airsub models download ko` installs one")?;
        }
        write_files(&mut out, &files)?;
    }
    if let Some(dir) = layout.old_models() {
        let files = files_in(&dir)?;
        if !files.is_empty() {
            writeln!(out, "Models of an older version in {}", dir.display())?;
            write_files(&mut out, &files)?;
        }
    }

    writeln!(
        out,
        "Settings in {}",
        layout.config_in_use(config).display()
    )?;
    match Config::load(config, layout) {
        Ok(config) => {
            for (key, path) in [
                ("asr.model", &config.asr.model),
                ("asr.vad_model", &config.asr.vad_model),
            ] {
                let missing = if path.is_file() { "" } else { " (missing)" };
                writeln!(out, "  {key}: {}{missing}", path.display())?;
            }
        }
        Err(e) => writeln!(out, "  cannot be used: {e:#}")?,
    }
    Ok(out)
}

/// Names and sizes of the files in `dir`, whatever they are called. None if there is no such directory.
fn files_in(dir: &Path) -> Result<Vec<(String, u64)>> {
    let context = || format!("cannot list {}", dir.display());
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(context)?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.with_context(context)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Follows links.
        let Ok(meta) = fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_file() && (!name.starts_with('.') || name.starts_with(UNFINISHED)) {
            // A name must not be able to control the terminal.
            let name = name.replace(char::is_control, "\u{fffd}");
            files.push((name, meta.len()));
        }
    }
    files.sort();
    Ok(files)
}

fn write_files(out: &mut String, files: &[(String, u64)]) -> std::fmt::Result {
    for (name, size) in files {
        let note = if name.starts_with(UNFINISHED) {
            "; unfinished download, can be deleted if none is running"
        } else if name.ends_with(".gz") {
            "; compressed, must be unpacked first"
        } else {
            ""
        };
        writeln!(out, "  {name} ({}{note})", megabytes(*size))?;
    }
    Ok(())
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// Checks the names, before anything is created or downloaded.
pub fn check_names(wanted: &[String]) -> Result<()> {
    wanted.iter().try_for_each(|name| find(name).map(drop))
}

/// Installs the models called `wanted` and the voice detection model, except what is there already. Does not change the
/// settings, but says how to.
pub fn download(layout: &Layout, config: Option<&Path>, wanted: &[String]) -> Result<()> {
    let mut models: Vec<&Published> = Vec::new();
    for name in wanted {
        let model = find(name)?;
        if !models.iter().any(|m| m.name == model.name) {
            models.push(model);
        }
    }
    let mut files: Vec<_> = models.iter().map(|m| (Kind::Asr, *m)).collect();
    files.push((Kind::Vad, &VAD));

    let client = Client::builder()
        .user_agent("airsub")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(60 * 60))
        .build()
        .context("cannot set up HTTP")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("cannot start the download runtime")?;
    let cancelled = cancel_on_signal()?;
    let result = runtime.block_on(async {
        tokio::select! {
            result = install_all(&client, SOURCE, layout, &files) => result,
            // Dropping the download deletes its temporary file.
            () = cancelled.notified() => bail!("cancelled; files that were complete are kept"),
        }
    });
    // Not waiting for a name lookup that hangs.
    runtime.shutdown_background();
    result?;

    let used = Config::load(config, layout).map(|c| c.asr.model);
    for model in models {
        let path = layout.models(Kind::Asr).join(model.name);
        if used.as_ref().is_ok_and(|used| *used == path) {
            println!(
                "The settings select {}: start `airsub` to use it.",
                model.name
            );
        } else {
            println!(
                "To use {0}, set model = \"{0}\" under [asr] in {1}. languages there must be [] or name languages \
                 of that model.",
                model.name,
                layout.config_in_use(config).display()
            );
        }
    }
    Ok(())
}

/// Ctrl+C would end the program without deleting the temporary file. A second one does.
fn cancel_on_signal() -> Result<Arc<Notify>> {
    let cancelled = Arc::new(Notify::new());
    let notify = cancelled.clone();
    let asked = AtomicBool::new(false);
    ctrlc::set_handler(move || {
        if asked.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
        notify.notify_one();
    })
    .context("cannot handle Ctrl+C")?;
    Ok(cancelled)
}

/// Tries every file, also after one failed.
async fn install_all(
    client: &Client,
    source: &str,
    layout: &Layout,
    files: &[(Kind, &Published)],
) -> Result<()> {
    let mut failed = 0;
    for (kind, file) in files {
        let dir = layout.models(*kind);
        match install(client, source, file, &dir).await {
            Ok(what) => println!("{}: {what}", dir.join(file.name).display()),
            Err(e) => {
                eprintln!("airsub: {}: {e:#}", file.name);
                failed += 1;
            }
        }
    }
    ensure!(
        failed == 0,
        "{failed} of {} files not installed; the same command tries those again",
        files.len()
    );
    Ok(())
}

async fn install(
    client: &Client,
    source: &str,
    file: &Published,
    dir: &Path,
) -> Result<&'static str> {
    let path = dir.join(file.name);
    if !is_present(&path) {
        println!("downloading {} ({})", file.name, megabytes(file.size));
        let part = fetch(client, source, file, dir).await?;
        let new = paths::publish(part, &path)
            .with_context(|| format!("cannot create {}", path.display()))?;
        if new {
            return Ok("installed");
        }
        // Something else created it in the meantime.
    }
    let Some(expected) = file.sha256 else {
        ensure!(path.is_file(), "{} is not a file", path.display());
        return Ok("already there, left as it is (its content was not checked)");
    };
    let mut hash = Sha256::new();
    File::open(&path)
        .and_then(|mut f| io::copy(&mut f, &mut HashWriter(&mut hash)))
        .with_context(|| format!("cannot read {}", path.display()))?;
    ensure!(
        hex(&hash.finalize()) == expected,
        "{} is there already, but is damaged or a different model. It was left as it is: move or rename it, then \
         download again",
        path.display()
    );
    Ok("already installed")
}

/// Downloads and unpacks `file` into a temporary file in `dir`, a piece at a time, and checks it.
async fn fetch(
    client: &Client,
    source: &str,
    file: &Published,
    dir: &Path,
) -> Result<NamedTempFile> {
    let part = paths::new_file(dir)
        .with_context(|| format!("cannot create a file in {}", dir.display()))?;
    let mut response = client
        .get(format!("{source}/{}.gz", file.name))
        .send()
        .await
        .context("cannot download")?;
    let status = response.status();
    ensure!(
        status == StatusCode::OK,
        "the server answered HTTP {status}"
    );
    let wrong_size = "the server sent a file of the wrong size";
    if let Some(size) = response.content_length() {
        ensure!(size == file.size, wrong_size);
    }

    // Git's id of a file is the hash of this and the content.
    let mut packed = Sha1::new_with_prefix(format!("blob {}\0", file.size));
    let mut unpacked = GzDecoder::new(Unpacked {
        file: part,
        hash: Sha256::new(),
        left: MAX_UNPACKED,
    });
    let mut progress = Progress::new(file.size);
    let mut received = 0;
    while let Some(chunk) = response.chunk().await.context("the download broke off")? {
        received += chunk.len() as u64;
        ensure!(received <= file.size, wrong_size);
        packed.update(&chunk);
        unpacked.write_all(&chunk).context("cannot unpack")?;
        progress.show(received);
    }
    drop(progress);
    ensure!(received == file.size, wrong_size);
    let mismatch = "the download does not match the published file";
    ensure!(hex(&packed.finalize()) == file.blob, mismatch);
    let Unpacked {
        file: part, hash, ..
    } = unpacked.finish().context("cannot unpack")?;
    if let Some(expected) = file.sha256 {
        ensure!(hex(&hash.finalize()) == expected, mismatch);
    }
    Ok(part)
}

/// Where unpacked data goes.
struct Unpacked {
    file: NamedTempFile,
    hash: Sha256,
    left: u64,
}

impl Write for Unpacked {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.left {
            return Err(io::Error::other("the unpacked file is too large"));
        }
        let written = self.file.write(data)?;
        self.hash.update(&data[..written]);
        self.left -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.update(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// A percentage, only where someone can see it change.
struct Progress {
    size: u64,
    shown: Option<u64>,
    visible: bool,
}

impl Progress {
    fn new(size: u64) -> Self {
        Self {
            size,
            shown: None,
            visible: io::stderr().is_terminal(),
        }
    }

    fn show(&mut self, received: u64) {
        let percent = received * 100 / self.size.max(1);
        if self.visible && self.shown != Some(percent) {
            self.shown = Some(percent);
            eprint!("\r  {percent:3}%");
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.shown.is_some() {
            eprint!("\r      \r");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::path::PathBuf;

    fn gzip(content: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        encoder.write_all(content).unwrap();
        encoder.finish().unwrap()
    }

    /// Describes a file with `content` as if it were in the catalog.
    fn published(name: &'static str, content: &[u8]) -> Published {
        let packed = gzip(content);
        let mut blob = Sha1::new_with_prefix(format!("blob {}\0", packed.len()));
        blob.update(&packed);
        Published {
            name,
            size: packed.len() as u64,
            blob: hex(&blob.finalize()).leak(),
            sha256: Some(hex(&Sha256::digest(content)).leak()),
        }
    }

    /// Answers one request with each of `answers`, on this computer. Returns the address and the paths asked for.
    fn serve(answers: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/models", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                asked.push(request.split(' ').nth(1).unwrap().to_string());
                // The client may hang up early.
                let _ = stream.write_all(&answer);
            }
            asked
        });
        (address, thread)
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        answer(&format!("content-length: {}\r\n", body.len()), body)
    }

    fn answer(headers: &str, body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 200 OK\r\nconnection: close\r\n{headers}\r\n");
        [head.as_bytes(), body].concat()
    }

    fn block_on<T>(work: impl Future<Output = T>) -> T {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.enable_all().build().unwrap().block_on(work)
    }

    fn client() -> Client {
        let timeout = Duration::from_secs(10);
        let client = Client::builder().no_proxy().timeout(timeout);
        client.build().unwrap()
    }

    fn home() -> (tempfile::TempDir, Layout) {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path().join(".airsub"), None);
        layout.prepare().unwrap();
        (dir, layout)
    }

    fn count(dir: PathBuf) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn catalog_is_complete_and_plain() {
        assert_eq!(ASR.len(), 38);
        let mut names = std::collections::HashSet::new();
        let mut blobs = std::collections::HashSet::new();
        for file in ASR.iter().chain([&VAD]) {
            let is_hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            assert!(file.blob.len() == 40 && is_hex(file.blob), "{}", file.name);
            assert!(file.sha256.is_none_or(|s| s.len() == 64 && is_hex(s)));
            assert!((1_000_000..40_000_000).contains(&file.size));
            assert!(names.insert(file.name) && blobs.insert(file.blob));
        }
        for model in ASR {
            assert_eq!(format!("{}.tzf", model.stem()), model.name);
            assert_eq!(find(model.stem()).unwrap().name, model.name);
        }
    }

    #[test]
    fn models_are_found_by_name_or_language() {
        for (wanted, name) in [
            ("ko", "ko.tzf"),
            ("KO.tzf", "ko.tzf"),
            ("en", "en-es-it-pt.tzf"),
            ("de", "fr-de.tzf"),
            ("fa", "fa.tzf"),
            ("en-fa", "en-fa.tzf"),
        ] {
            assert_eq!(find(wanted).unwrap().name, name);
        }
        for wanted in [
            "",
            "xx",
            "../ko",
            "ko/../ja",
            "silero_vad.onnx",
            "http://x/ko",
        ] {
            let error = find(wanted).err().unwrap().to_string();
            assert!(error.contains("en-es-it-pt, "), "{error}");
        }
        assert_eq!(published_name(Path::new("/x/ja.tzf")), Some("ja"));
        assert_eq!(published_name(Path::new("/x/model.tzf")), None);
    }

    #[test]
    fn installs_once_and_then_only_what_is_missing() {
        let (_dir, layout) = home();
        let content: Vec<u8> = (0..300_000u32).flat_map(u32::to_le_bytes).collect();
        let (model, vad) = (published("ko.tzf", &content), published("v.onnx", b"vad"));
        let files = [(Kind::Asr, &model), (Kind::Vad, &vad)];
        let (url, server) = serve(vec![
            ok(&gzip(&content)),
            ok(&gzip(b"vad")),
            ok(&gzip(b"vad")),
        ]);
        let config = fs::read(layout.config_file()).unwrap();

        block_on(install_all(&client(), &url, &layout, &files)).unwrap();
        let path = layout.models(Kind::Asr).join("ko.tzf");
        assert!(fs::read(&path).unwrap() == content);
        block_on(install_all(&client(), &url, &layout, &files)).unwrap();
        fs::remove_file(layout.models(Kind::Vad).join("v.onnx")).unwrap();
        block_on(install_all(&client(), &url, &layout, &files)).unwrap();

        let asked = [
            "/models/ko.tzf.gz",
            "/models/v.onnx.gz",
            "/models/v.onnx.gz",
        ];
        assert_eq!(server.join().unwrap(), asked);
        assert_eq!(count(layout.models(Kind::Asr)), 1);
        assert_eq!(count(layout.models(Kind::Vad)), 1);
        assert_eq!(fs::read(layout.config_file()).unwrap(), config);
    }

    #[test]
    fn a_different_file_is_reported_and_kept() {
        let (_dir, layout) = home();
        let (model, vad) = (published("ko.tzf", b"new"), published("v.onnx", b"vad"));
        let path = layout.models(Kind::Asr).join("ko.tzf");
        fs::write(&path, "mine").unwrap();
        let (url, server) = serve(vec![ok(&gzip(b"vad"))]);
        let files = [(Kind::Asr, &model), (Kind::Vad, &vad)];
        let error = block_on(install_all(&client(), &url, &layout, &files)).unwrap_err();
        assert!(error.to_string().starts_with("1 of 2 files"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        // The other one was still installed.
        assert_eq!(server.join().unwrap().len(), 1);
        assert_eq!(count(layout.models(Kind::Vad)), 1);
    }

    #[test]
    fn damaged_downloads_leave_nothing_behind() {
        let content = b"some model that is not too short";
        let good = gzip(content);
        let model = published("ko.tzf", content);
        let mut flipped = good.clone();
        flipped[good.len() / 2] ^= 1;
        let mut header = good.clone();
        header[4] ^= 1; // the time: unpacks to the same content
        let wrong_hash = Published {
            sha256: Some("00"),
            ..published("ko.tzf", content)
        };
        let half = &good[..good.len() / 2];
        let longer = [&good[..], b"x"].concat();
        let not_found = b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n".to_vec();
        let redirect =
            b"HTTP/1.1 302 Found\r\nlocation: /other\r\ncontent-length: 0\r\n\r\n".to_vec();
        for (case, model, answer) in [
            ("flipped bit", &model, ok(&flipped)),
            ("other header", &model, ok(&header)),
            ("other content", &wrong_hash, ok(&good)),
            ("not gzip", &model, ok(&vec![b'x'; good.len()])),
            ("wrong length", &model, ok(&longer)),
            ("too long", &model, answer("", &longer)),
            ("cut off", &model, answer("", half)),
            (
                "broken off",
                &model,
                answer(&format!("content-length: {}\r\n", good.len()), half),
            ),
            ("missing", &model, not_found),
            ("redirect", &model, redirect),
        ] {
            let (_dir, layout) = home();
            let (url, server) = serve(vec![answer]);
            let dir = layout.models(Kind::Asr);
            let client = Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let result = block_on(install(&client, &url, model, &dir));
            assert!(result.is_err(), "{case}");
            assert_eq!(count(dir), 0, "{case}");
            server.join().unwrap();
        }
    }

    #[test]
    fn an_abandoned_download_leaves_nothing_behind() {
        let (_dir, layout) = home();
        let model = published("ko.tzf", b"some model");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let headers = format!("content-length: {}\r\n", model.size);
        let dir = layout.models(Kind::Asr);
        let during = dir.clone();
        let (sent, started) = tokio::sync::oneshot::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_ne!(stream.read(&mut [0; 1024]).unwrap(), 0); // the request
            stream
                .write_all(&answer(&headers, &gzip(b"some model")[..5]))
                .unwrap();
            sent.send(count(during)).unwrap();
            // Says nothing more until the client hangs up.
            let _ = io::copy(&mut stream, &mut io::sink());
        });
        let client = client();
        let files = block_on(async {
            tokio::select! {
                _ = install(&client, &url, &model, &dir) => panic!("cannot have finished"),
                files = started => files.unwrap(),
            }
        });
        assert_eq!(files, 1);
        assert_eq!(count(dir), 0);
        server.join().unwrap();
    }

    #[test]
    fn unpacking_is_bounded() {
        let mut unpacked = Unpacked {
            file: tempfile::NamedTempFile::new().unwrap(),
            hash: Sha256::new(),
            left: 4,
        };
        unpacked.write_all(b"123").unwrap();
        assert!(unpacked.write_all(b"45").is_err());
    }

    #[test]
    fn list_shows_any_name_and_what_is_used() {
        let (_dir, layout) = home();
        let empty = list(&layout, None).unwrap();
        assert_eq!(empty.matches("  none; ").count(), 2, "{empty}");
        assert_eq!(empty.matches("(missing)").count(), 2, "{empty}");

        let dir = layout.models(Kind::Asr);
        for name in [
            "ko.tzf",
            "내 모델.bin",
            "ja.tzf.gz",
            ".DS_Store",
            ".airsub-x.part",
        ] {
            fs::write(dir.join(name), "x").unwrap();
        }
        let text = list(&layout, None).unwrap();
        for shown in ["ko.tzf (", "내 모델.bin (", "unpacked first", "unfinished"] {
            assert!(text.contains(shown), "{text}");
        }
        assert!(!text.contains(".DS_Store"), "{text}");
        assert_eq!(text.matches("(missing)").count(), 1, "{text}");

        // Broken settings do not hide the models.
        fs::write(layout.config_file(), "nonsense").unwrap();
        let text = list(&layout, None).unwrap();
        assert!(text.contains("ko.tzf (") && text.contains("cannot be used"));
    }
}
