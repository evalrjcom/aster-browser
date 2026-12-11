//! Experimental per-document QuickJS-NG runtime.
//! No host filesystem, sockets, modules, cookies, or privileged callbacks are exposed.
use aster_browser::cancel::Cancellation;
use rquickjs::{Context, Function, Object, Persistent, Runtime};
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value as Json};
use std::time::{Duration, Instant};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
};

fn tree(
    el: ElementRef<'_>,
    depth: usize,
    budget: &mut usize,
    cancel: Cancellation<'_>,
) -> Result<Json, String> {
    cancel.check().map_err(|_| "Navigation cancelled")?;
    if depth > 48 || *budget == 0 {
        return Ok(json!(null));
    }
    *budget -= 1;
    let tag = el.value().name();
    if matches!(tag, "script" | "style" | "template" | "svg") {
        return Ok(json!(null));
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
            children.push(tree(e, depth + 1, budget, cancel)?);
        } else if let Some(t) = child.value().as_text() {
            *budget -= 1;
            children.push(json!(t.to_string()));
        }
    }
    Ok(
        json!({"tag":tag,"attrs":attrs,"children":children,"hidden":el.value().attr("hidden").is_some()}),
    )
}

const BOOTSTRAP: &str = r#"
((tree, originalTitle) => {
  let bodyDirty = false;
  const parents = new WeakMap();
  const elements = new WeakMap();
  function eventTarget(target){const listeners=new Map();target.addEventListener=(type,fn)=>{if(typeof fn!=="function")return;const list=listeners.get(String(type))||[];list.push(fn);listeners.set(String(type),list);};target.removeEventListener=(type,fn)=>{const k=String(type);listeners.set(k,(listeners.get(k)||[]).filter(f=>f!==fn));};target.dispatchEvent=(event)=>{if(!event||!event.type)throw new TypeError("Invalid event");event.target=target;for(const fn of [...(listeners.get(String(event.type))||[])])fn.call(target,event);return !event.defaultPrevented;};return target;}
  globalThis.Event=class Event{constructor(type){this.type=String(type);this.defaultPrevented=false;}preventDefault(){this.defaultPrevented=true;}};
  function node(raw) {
    if (typeof raw === 'string') return raw;
    if (!raw) return '';
    const children = raw.children.map(node);
    const n = eventTarget({
      tagName: raw.tag.toUpperCase(), id: raw.attrs.id || '', className: raw.attrs.class || '',
      value: raw.attrs.value || '',
      get children() { return [...children]; },
      get parentNode() { return parents.get(this) || null; },
      appendChild(child) {
        if (typeof child !== 'string' && !elements.has(child)) throw new TypeError('Expected a node');
        // Reject ancestor insertion and move an existing node instead of duplicating it.
        for (let ancestor = this; ancestor; ancestor = parents.get(ancestor)) {
          if (ancestor === child) throw new Error('Cannot insert an ancestor');
        }
        const old = parents.get(child);
        if (old) old.removeChild(child);
        if (elements.has(child)) parents.set(child, this);
        children.push(child);
        bodyDirty = true;
        return child;
      },
      removeChild(child) {
        const index = children.indexOf(child);
        if (index < 0) throw new Error('Not a child');
        children.splice(index, 1);
        if (elements.has(child)) parents.delete(child);
        bodyDirty = true;
        return child;
      },
      setAttribute(key,value){key=String(key);if(key==='id')this.id=String(value);else if(key==='class')this.className=String(value);else if(key==='value')this.value=String(value);},
      get textContent() { return children.map(child => typeof child === 'string' ? child : child.textContent).join(''); },
      set textContent(value) {
        for (const child of children) if (elements.has(child)) parents.delete(child);
        children.splice(0, children.length, String(value));
        bodyDirty = true;
      },
    });
    elements.set(n, {children, hidden: raw.hidden});
    for (const child of children) if (elements.has(child)) parents.set(child, n);
    return n;
  }
  const body = node(tree);
  function renderedText(root) {
    if (typeof root === 'string') return root;
    const {children, hidden} = elements.get(root);
    return hidden ? '' : children.map(renderedText).filter(Boolean).join(' ');
  }
  function find(root,test){if(typeof root==='string')return null;if(test(root))return root;
    for(const c of elements.get(root).children){const hit=find(c,test);if(hit)return hit;}return null;}
  const document=eventTarget({body,
    getElementById(id){return find(body,n=>n.id===String(id));},
    querySelector(s){s=String(s);return find(body,n=>s[0]==='#'?n.id===s.slice(1):s[0]==='.'?n.className.split(/\s+/).includes(s.slice(1)):n.tagName===s.toUpperCase());},
    createElement(tag){return node({tag:String(tag),attrs:{},children:[]});},
    createTextNode(text){return String(text);},
    readyState:"loading"
  });
  let title=originalTitle;
  Object.defineProperty(document,'title',{get:()=>title,set:v=>{title=String(v);}});
  globalThis.document=document;
  globalThis.window=eventTarget(globalThis);
  // Rust retains these functions privately so ordinary page globals cannot replace them.
  return {
    ready() { document.readyState="interactive"; document.dispatchEvent(new Event("DOMContentLoaded")); },
    load() { document.readyState="complete"; globalThis.dispatchEvent(new Event("load")); },
    result() { return {title, text: bodyDirty ? renderedText(body) : null}; },
  };
})
"#;

fn prepare(doc: &Html, title: &str, cancel: Cancellation<'_>) -> Result<Option<Json>, String> {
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
    let raw = tree(body, 0, &mut budget, cancel)?;
    // AUDIT: limit the serialized DOM transferred to the engine.
    if raw.to_string().len() > 2 * 1024 * 1024 {
        return Err("DOM budget exceeded".into());
    }
    Ok(Some(json!({"tree":raw,"title":title,"scripts":scripts})))
}
fn execute(input: Json) -> Result<Option<(String, Option<String>)>, String> {
    let raw = &input["tree"];
    let title = input["title"].as_str().ok_or("Invalid title")?;
    let scripts = input["scripts"].as_array().ok_or("Invalid scripts")?;
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(32 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    let deadline = Instant::now() + Duration::from_millis(200);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let (ready, load, result) = context
        .with(|ctx| {
            let start: Function = ctx.eval(BOOTSTRAP)?;
            let tree = ctx.json_parse(raw.to_string())?;
            let hooks: Object = start.call((tree, title))?;
            Ok::<_, rquickjs::Error>((
                Persistent::save(&ctx, hooks.get::<_, Function>("ready")?),
                Persistent::save(&ctx, hooks.get::<_, Function>("load")?),
                Persistent::save(&ctx, hooks.get::<_, Function>("result")?),
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut jobs_left = 10_000;
    // Every script and lifecycle event ends in a bounded microtask checkpoint.
    let mut drain_jobs = || {
        while runtime.is_job_pending() {
            if jobs_left == 0 || Instant::now() >= deadline {
                return Err("JavaScript microtask budget exceeded");
            }
            jobs_left -= 1;
            runtime
                .execute_pending_job()
                .map_err(|_| "JavaScript microtask failed")?;
        }
        Ok(())
    };
    for script in scripts {
        let script = script.as_str().ok_or("Invalid script")?;
        context
            .with(|ctx| ctx.eval::<(), _>(script))
            .map_err(|e| e.to_string())?;
        drain_jobs()?;
    }
    for hook in [ready, load] {
        context
            .with(|ctx| hook.restore(&ctx)?.call::<_, ()>(()))
            .map_err(|e| e.to_string())?;
        drain_jobs()?;
    }
    let (updated_title, text): (String, Option<String>) = context
        .with(|ctx| {
            let data: Object = result.restore(&ctx)?.call(())?;
            Ok::<_, rquickjs::Error>((data.get("title")?, data.get("text")?))
        })
        .map_err(|e| e.to_string())?;
    if text
        .as_ref()
        .is_some_and(|text| text.len() > 2 * 1024 * 1024)
    {
        return Err("Script result budget exceeded".into());
    }
    if updated_title == title && text.is_none() {
        return Ok(None);
    }
    Ok(Some((
        updated_title
            .chars()
            .take(512)
            .collect::<String>()
            .replace('\0', "\u{fffd}"),
        text.map(|text| text.replace('\0', "\u{fffd}")),
    )))
}

// Production JS is executed in a short-lived child, never in the GUI/network process.
pub fn run_isolated(
    doc: &Html,
    title: &str,
    cancel: Cancellation<'_>,
) -> Result<Option<(String, Option<String>)>, String> {
    let Some(input) = prepare(doc, title, cancel)? else {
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
    cancel.check().map_err(|_| "Navigation cancelled")?;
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
            Ok(None) if Instant::now() < deadline && !cancel.is_cancelled() => {
                thread::sleep(Duration::from_millis(10));
            }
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
    cancel.check().map_err(|_| "Navigation cancelled")?;
    if status.is_none_or(|s| !s.success()) {
        return Err("JavaScript worker failed or timed out".into());
    }
    wrote.map_err(|e| e.to_string())?;
    if output.len() > 3 * 1024 * 1024 {
        return Err("Worker output budget exceeded".into());
    }
    serde_json::from_slice::<Result<Option<(String, Option<String>)>, String>>(&output)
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
fn run_inline(html: &str, title: &str) -> Result<Option<(String, Option<String>)>, String> {
    match prepare(&Html::parse_document(html), title, Cancellation::never())? {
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
        assert!(result.1.unwrap().contains("New"));
    }
    #[test]
    fn title_only_changes_leave_the_native_body_intact() {
        let html = "<p><a href='/next'>Follow me</a></p><script>document.title='New'; globalThis.__asterResult = 'page data';</script>";
        assert_eq!(run_inline(html, "Old").unwrap(), Some(("New".into(), None)));
    }

    #[test]
    fn append_moves_nodes_and_rejects_cycles() {
        let html = "<div id='one'><span id='item'>Item</span></div><div id='two'></div><p hidden>Hidden</p><script>
            const one = document.getElementById('one'), two = document.getElementById('two'), item = document.getElementById('item');
            two.appendChild(item);
            if (item.parentNode !== two || one.children.length !== 0) throw Error('Not moved');
            let rejected = false;
            try { item.appendChild(two); } catch (_) { rejected = true; }
            if (!rejected) throw Error('Cycle');
        </script>";
        let (_, body) = run_inline(html, "").unwrap().unwrap();
        assert_eq!(body.as_deref(), Some("Item"));
    }

    #[test]
    fn csp_blocks_scripts() {
        assert!(run_inline("<meta http-equiv='Content-Security-Policy' content=\"script-src 'none'\"><script>document.title='Changed'</script>","Original").unwrap().is_none());
    }
    #[test]
    fn document_ready_event() {
        let r=run_inline("<p id=m>Before</p><script>document.addEventListener('DOMContentLoaded',()=>{document.getElementById('m').textContent='Ready'})</script>","Title").unwrap().unwrap();
        assert!(r.1.unwrap().contains("Ready"));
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
