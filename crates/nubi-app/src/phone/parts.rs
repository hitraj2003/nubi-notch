//! Controls, music, clipboard, timer, note, shelf, PC health and the daily summary, for the phone.
//! Most of it lives on the UI thread: `Stage::show_phone` fills `NativeHost::parts`, and `NativeHost::on_ui` does what the phone asks for.
use crate::host::{NativeHost, BUSY};
use crate::{controls, daily, media, tools::{phone as tools, Tools}};
use base64::Engine;
use nubi_core::{activity, settings::data_dir};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod upload;

/// These are answered here.
pub const ACTIONS: &[&str] = &["set", "press", "output", "play", "skip", "seek", "lyrics", "get", "put", "timer", "note", "daily", "daily-write"];
/// These run beside the others, because they take long.
pub const SLOW: &[&str] = &["lyrics", "get", "daily", "daily-write"];

/// One message to the phone holds 40 MB, and base64 makes three bytes into four.
const LARGEST: usize = 29_000_000;
const FINISHED: Duration = Duration::from_secs(30);

type Done = Result<(Value, Option<String>), String>;

/// Adds the parts to what the phone sees. Quick: it is called every 0.4 s.
pub fn view(host: &NativeHost, view: &mut Value) {
    for (part, value) in host.parts().iter() {
        view[part.as_str()] = value.clone();
    }
    view["today"] = json!({ "finished": finished() });
}

/// Turns the agents finished today. From the notes on disk, so it is not read each time.
fn finished() -> usize {
    static READ: Mutex<Option<(Instant, usize)>> = Mutex::new(None);
    let mut read = lock(&READ);
    match *read {
        Some((at, count)) if at.elapsed() < FINISHED => count,
        _ => {
            let count = activity::read(&data_dir(), chrono::Local::now().date_naive()).iter().filter(|entry| !entry.failed).count();
            *read = Some((Instant::now(), count));
            count
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

/// The switches were asked before. The text is for "What it did today"; None: not worth a line.
pub fn act(host: &NativeHost, phone: &str, action: &Value) -> Done {
    let asked = action.clone();
    match action["do"].as_str().unwrap_or_default() {
        "set" | "press" => quiet(host.on_ui(move |stage| controls::phone::act(stage, &asked))?),
        "output" | "play" | "skip" | "seek" => quiet(host.on_ui(move |stage| media::phone::act(stage, &asked))?),
        "lyrics" => Ok((media::phone::lyrics(host)?, None)),
        "get" => get(host, action),
        "put" => match upload::part(phone, action, Instant::now())? {
            Some(whole) => put(host, whole),
            None => Ok((Value::Null, None)),
        },
        "timer" => {
            let minutes = match &action["minutes"] {
                Value::Null => None,
                minutes => Some(minutes.as_u64().ok_or("How many minutes?")?),
            };
            host.on_ui(move |stage| Tools::set_timer(stage.tools, stage.ui, minutes))??;
            let one = if minutes == Some(1) { "" } else { "s" };
            Ok((Value::Null, Some(minutes.map_or_else(|| "Stopped the timer".into(), |minutes| format!("Started a timer for {minutes} minute{one}")))))
        }
        // The phone stores it while someone types: no line for each.
        "note" => {
            let text = action["text"].as_str().ok_or("Which text?")?.to_owned();
            let version = action["version"].as_u64().ok_or("Which version?")?;
            quiet(host.on_ui(move |stage| Tools::set_note(stage.tools, stage.ui, &text, version))?.map(|()| None))
        }
        "daily" => Ok((host.on_ui(|_| daily::for_phone())?.lines(), None)),
        "daily-write" => write_daily(host, action),
        _ => Err("This Nubi does not know that. Update it.".into()),
    }
}

fn quiet(result: Result<Option<String>, String>) -> Done {
    result.map(|text| (Value::Null, text))
}

fn get(host: &NativeHost, action: &Value) -> Done {
    let of = action["of"].as_str().ok_or("Which one?")?.to_owned();
    let small = action["small"].as_bool().unwrap_or(false);
    let mut said = None;
    let data = match action["what"].as_str().unwrap_or_default() {
        "clip" => {
            let clip = host.on_ui(move |stage| stage.tools.try_borrow().map(|tools| tools.clip(&of)))?.map_err(|_| BUSY)?;
            tools::clip_file(&clip.ok_or("This is no longer in the clipboard list of the PC")?, small)?
        }
        "shelf" => {
            let path = host.on_ui(move |stage| stage.tools.try_borrow().map(|tools| tools.shelf_file(&of)))?.map_err(|_| BUSY)?.ok_or("This is no longer on the shelf")?;
            if small {
                tools::preview(&path)?
            } else {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let found = std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file).ok_or_else(|| format!("{name} is no longer there"))?;
                // Asked before it is read.
                fits(found.len() as usize)?;
                said = Some(format!("Took {name} from the shelf"));
                std::fs::read(&path).map_err(|error| format!("{name} could not be read: {error}"))?
            }
        }
        "art" => {
            let art = host.on_ui(move |stage| stage.music.try_borrow().map(|music| music.cover(&of)))?.map_err(|_| BUSY)?;
            tools::png(&art.ok_or("This picture is gone")?)?
        }
        _ => return Err("The PC does not know that".into()),
    };
    fits(data.len())?;
    Ok((json!({ "data": base64::engine::general_purpose::STANDARD.encode(data) }), said))
}

fn fits(bytes: usize) -> Result<(), String> {
    if bytes > LARGEST { Err(format!("This is too large for the phone. {} MB fit.", LARGEST / 1_000_000)) } else { Ok(()) }
}

fn put(host: &NativeHost, whole: upload::Upload) -> Done {
    if whole.what == "clip" {
        let (clip, said) = if whole.kind == "image" {
            (tools::from_photo(&whole.data)?, "Sent a picture to the clipboard")
        } else {
            let text = String::from_utf8(whole.data).map_err(|_| "This text could not be read")?;
            // Windows ends a copied text at the first of these.
            let text = text.replace('\0', "");
            if text.is_empty() {
                return Err("There is no text in it".into());
            }
            (tools::Payload::Text(text), "Sent text to the clipboard")
        };
        host.on_ui(move |stage| stage.tools.try_borrow_mut().map_err(|_| BUSY.to_string())?.take_clip(stage.ui, clip))??;
        return Ok((Value::Null, Some(said.into())));
    }
    let folder = host.on_ui(|stage| stage.tools.try_borrow().map(|tools| tools.shelf_folder()))?.map_err(|_| BUSY)?;
    let file = tools::receive(&folder, &whole.name, &whole.data)?;
    let listed = file.clone();
    let result = host.on_ui(move |stage| stage.tools.try_borrow_mut().map_err(|_| BUSY.to_string())?.list_file(stage.ui, listed));
    if let Err(error) = result.and_then(|result| result) {
        // Its own folder, made just now: it would come up on the shelf at the next start.
        let _ = file.parent().map(std::fs::remove_dir_all);
        return Err(error);
    }
    Ok((Value::Null, Some(format!("Put {} on the shelf", file.file_name().unwrap_or_default().to_string_lossy()))))
}

fn write_daily(host: &NativeHost, action: &Value) -> Done {
    static WRITING: AtomicBool = AtomicBool::new(false);
    struct One;
    impl Drop for One {
        fn drop(&mut self) {
            WRITING.store(false, Ordering::Release);
        }
    }
    let format = action["format"].as_str().ok_or("Which format?")?;
    let ids: Vec<&str> = action["lines"].as_array().ok_or("Which lines?")?.iter().filter_map(Value::as_str).collect();
    if WRITING.swap(true, Ordering::AcqRel) {
        return Err("The PC is already writing a summary".into());
    }
    let _one = One;
    let (date, report) = host.on_ui(|_| daily::for_phone())?.write(format, &ids)?;
    let text = report.text.clone();
    // The phone has its text also when the page on the PC cannot take it now.
    let _ = host.on_ui(move |_| daily::add_report(date, report));
    Ok((json!({ "text": text }), Some("Wrote a summary of the day".into())))
}

#[cfg(test)]
mod tests;
