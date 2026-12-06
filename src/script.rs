//! Experimental per-document QuickJS-NG runtime.
//! No host filesystem, sockets, modules, cookies, or privileged callbacks are exposed.
use rquickjs::{Context, Runtime, Value};
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value as Json};
use std::time::{Duration, Instant};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
};

fn tree(el: ElementRef<'_>, depth: usize, budget: &mut usize) -> Json {
    if depth > 48 || *budget == 0 {
        return json!(null);
    }
    *budget -= 1;
    let tag = el.value().name();
    if matches!(tag, "script" | "style" | "template" | "svg") {
        return json!(null);
    }
    let attrs = el
        .value()
        .attrs()
        .filter(|(k, _)| matches!(*k, "id" | "class" | "name" | "value" | "type"))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut children = Vec::new();
    for child in el.children() {
        if *budget == 0 {
            break;
        }
        if let Some(e) = ElementRef::wrap(child) {
            children.push(tree(e, depth + 1, budget));
        } else if let Some(t) = child.value().as_text() {
            *budget -= 1;
            children.push(json!(t.to_string()));
        }
    }
    json!({"tag":tag,"attrs":attrs,"children":children})
}

const BOOTSTRAP: &str = r#"
(() => {
  let dirty=false;
  function eventTarget(target){const listeners=new Map();target.addEventListener=(type,fn)=>{if(typeof fn!=="function")return;const list=listeners.get(String(type))||[];list.push(fn);listeners.set(String(type),list);};target.removeEventListener=(type,fn)=>{const k=String(type);listeners.set(k,(listeners.get(k)||[]).filter(f=>f!==fn));};target.dispatchEvent=(event)=>{if(!event||!event.type)throw new TypeError("Invalid event");event.target=target;for(const fn of [...(listeners.get(String(event.type))||[])])fn.call(target,event);return !event.defaultPrevented;};return target;}
  globalThis.Event=class Event{constructor(type){this.type=String(type);this.defaultPrevented=false;}preventDefault(){this.defaultPrevented=true;}};
  function node(raw) {
    if (typeof raw === 'string') return raw;
    if (!raw) return '';
    const n=eventTarget({tagName:raw.tag.toUpperCase(), id:raw.attrs.id||'', className:raw.attrs.class||'',
      value:raw.attrs.value||'', children:raw.children.map(node),
      appendChild(child){if(child===this)throw new Error('Self insertion');this.children.push(child);dirty=true;return child;},
      removeChild(child){const i=this.children.indexOf(child);if(i<0)throw new Error('Not a child');this.children.splice(i,1);dirty=true;return child;},
      setAttribute(key,value){key=String(key);if(key==='id')this.id=String(value);else if(key==='class')this.className=String(value);else if(key==='value')this.value=String(value);dirty=true;},
      get textContent(){return this.children.map(c=>typeof c==='string'?c:c.textContent).join(' ');},
      set textContent(v){this.children=[String(v)];dirty=true;}
    });
    return n;
  }
  const body=node(globalThis.__asterTree);
  function find(root,test){if(typeof root==='string')return null;if(test(root))return root;
    for(const c of root.children){const hit=find(c,test);if(hit)return hit;}return null;}
  const document=eventTarget({body,
    getElementById(id){return find(body,n=>n.id===String(id));},
    querySelector(s){s=String(s);return find(body,n=>s[0]==='#'?n.id===s.slice(1):s[0]==='.'?n.className.split(/\s+/).includes(s.slice(1)):n.tagName===s.toUpperCase());},
    createElement(tag){return node({tag:String(tag),attrs:{},children:[]});},
    createTextNode(text){return String(text);},
    readyState:"loading"
  });
  let title=globalThis.__asterTitle;
  Object.defineProperty(document,'title',{get:()=>title,set:v=>{title=String(v);dirty=true;}});
  globalThis.document=document;
  globalThis.window=eventTarget(globalThis);
  globalThis.__asterDOMContentLoaded=()=>{document.readyState="interactive";document.dispatchEvent(new Event("DOMContentLoaded"));};
  globalThis.__asterLoad=()=>{document.readyState="complete";globalThis.dispatchEvent(new Event("load"));};
  globalThis.__asterResult=()=>JSON.stringify({dirty,title,text:body.textContent});
})();
"#;

fn prepare(doc: &Html, title: &str) -> Result<Option<Json>, String> {
    // Conservative CSP handling: skip scripts if any document CSP is declared.
    if doc
        .select(&Selector::parse("meta[http-equiv]").unwrap())
        .any(|e| {
            e.value()
                .attr("http-equiv")
                .is_some_and(|v| v.eq_ignore_ascii_case("content-security-policy"))
        })
    {
        return Ok(None);
    }
    let scripts: Vec<String> = doc
        .select(&Selector::parse("script:not([src])").unwrap())
        .filter(|s| {
            matches!(
                s.value()
                    .attr("type")
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "" | "text/javascript" | "application/javascript"
            )
        })
        .take(16)
        .map(|e| e.text().collect::<String>())
        .collect();
    if scripts.is_empty() {
        return Ok(None);
    }
    if scripts.iter().map(String::len).sum::<usize>() > 256 * 1024 {
        return Err("Script budget exceeded".into());
    }
    let body = doc
        .select(&Selector::parse("body").unwrap())
        .next()
        .ok_or("No document body")?;
    let mut budget = 8000;
    let raw = tree(body, 0, &mut budget);
    // AUDIT: limit the serialized DOM transferred to the engine.
    if raw.to_string().len() > 2 * 1024 * 1024 {
        return Err("DOM budget exceeded".into());
    }
    Ok(Some(json!({"tree":raw,"title":title,"scripts":scripts})))
}
fn execute(input: Json) -> Result<Option<(String, String)>, String> {
    let raw = &input["tree"];
    let title = input["title"].as_str().ok_or("Invalid title")?;
    let scripts = input["scripts"].as_array().ok_or("Invalid scripts")?;
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(32 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    let deadline = Instant::now() + Duration::from_millis(200);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    context.with(|ctx| {
        let source = format!(
            "globalThis.__asterTree={};globalThis.__asterTitle={};",
            raw,
            json!(title)
        );
        ctx.eval::<Value, _>(source.as_bytes())
            .map_err(|e| e.to_string())?;
        ctx.eval::<Value, _>(BOOTSTRAP.as_bytes())
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(())
    })?;
    let mut jobs_left = 10_000;
    // Script tasks, DOMContentLoaded and load each end in a microtask checkpoint.
    // Count jobs across the entire document so self-queuing promises cannot starve it.
    for script in scripts
        .iter()
        .map(|value| value.as_str().ok_or("Invalid script"))
        .chain([Ok("__asterDOMContentLoaded()"), Ok("__asterLoad()")])
    {
        let script = script?;
        context
            .with(|ctx| ctx.eval::<(), _>(script))
            .map_err(|e| e.to_string())?;
        while runtime.is_job_pending() {
            if jobs_left == 0 || Instant::now() >= deadline {
                return Err("JavaScript microtask budget exceeded".into());
            }
            jobs_left -= 1;
            runtime
                .execute_pending_job()
                .map_err(|_| "JavaScript microtask failed")?;
        }
    }
    context.with(|ctx| {
        let result: String = ctx.eval("__asterResult()").map_err(|e| e.to_string())?;
        // AUDIT: cap results before parsing or passing them to FLTK.
        if result.len() > 2 * 1024 * 1024 {
            return Err("Script result budget exceeded".into());
        }
        let data: Json = serde_json::from_str(&result).map_err(|e| e.to_string())?;
        if data["dirty"].as_bool() != Some(true) {
            return Ok(None);
        }
        Ok(Some((
            data["title"]
                .as_str()
                .unwrap_or(title)
                .chars()
                .take(512)
                .collect::<String>()
                .replace('\0', "\u{fffd}"),
            data["text"]
                .as_str()
                .unwrap_or("")
                .replace('\0', "\u{fffd}"),
        )))
    })
}

// Production JS is executed in a short-lived child, never in the GUI/network process.
pub fn run_isolated(doc: &Html, title: &str) -> Result<Option<(String, String)>, String> {
    let Some(input) = prepare(doc, title)? else {
        return Ok(None);
    };
    let bytes = serde_json::to_vec(&input).map_err(|e| e.to_string())?;
    if bytes.len() > 3 * 1024 * 1024 {
        return Err("JS input budget exceeded".into());
    }
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command
        .arg("--js-worker")
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("No worker stdin")?;
    let stdout = child.stdout.take().ok_or("No worker stdout")?;
    let writer = thread::spawn(move || stdin.write_all(&bytes));
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(3 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let wrote = writer.join().map_err(|_| "Worker input thread failed")?;
    let output = reader
        .join()
        .map_err(|_| "Worker output thread failed")?
        .map_err(|e| e.to_string())?;
    if status.is_none_or(|s| !s.success()) {
        return Err("JavaScript worker failed or timed out".into());
    }
    wrote.map_err(|e| e.to_string())?;
    if output.len() > 3 * 1024 * 1024 {
        return Err("Worker output budget exceeded".into());
    }
    serde_json::from_slice::<Result<Option<(String, String)>, String>>(&output)
        .map_err(|e| e.to_string())?
}
pub fn worker_main() -> Result<(), String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    crate::worker_sandbox::enter()
        .map_err(|e| format!("Cannot restrict JavaScript worker: {e}"))?;
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(3 * 1024 * 1024 + 1)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > 3 * 1024 * 1024 {
        return Err("Worker input budget exceeded".into());
    }
    let input = serde_json::from_slice(&input).map_err(|e| e.to_string())?;
    let result = execute(input);
    serde_json::to_writer(std::io::stdout().lock(), &result).map_err(|e| e.to_string())
}
#[cfg(test)]
fn run_inline(html: &str, title: &str) -> Result<Option<(String, String)>, String> {
    match prepare(&Html::parse_document(html), title)? {
        Some(input) => execute(input),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updates_dom() {
        let html="<p id='message'>Old</p><script>document.getElementById('message').textContent='New';document.title='Changed';</script>";
        let result = run_inline(html, "Original").unwrap().unwrap();
        assert_eq!(result.0, "Changed");
        assert!(result.1.contains("New"));
    }
    #[test]
    fn csp_blocks_scripts() {
        assert!(run_inline("<meta http-equiv='Content-Security-Policy' content=\"script-src 'none'\"><script>document.title='Changed'</script>","Original").unwrap().is_none());
    }
    #[test]
    fn document_ready_event() {
        let r=run_inline("<p id=m>Before</p><script>document.addEventListener('DOMContentLoaded',()=>{document.getElementById('m').textContent='Ready'})</script>","Title").unwrap().unwrap();
        assert!(r.1.contains("Ready"));
    }
    #[test]
    fn microtasks_run_between_scripts_and_lifecycle_tasks() {
        let html = "<script>Promise.resolve().then(()=>document.title='Ready');</script>                    <script>if (document.title !== 'Ready') throw Error();                    document.addEventListener('DOMContentLoaded',()=>Promise.resolve().then(()=>document.title='Interactive'));                    window.addEventListener('load',()=>document.title+=' loaded');</script>";
        let (title, _) = run_inline(html, "Original").unwrap().unwrap();
        assert_eq!(title, "Interactive loaded");
    }
    #[test]
    fn self_queuing_microtasks_are_bounded() {
        let html = "<script>function next(){Promise.resolve().then(next)} next();</script>";
        assert!(run_inline(html, "Original").unwrap_err().contains("budget"));
    }

    #[test]
    fn time_limit() {
        assert!(run_inline("<script>while(true){}</script>", "Original").is_err());
    }
}
