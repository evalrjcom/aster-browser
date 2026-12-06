//! Experimental per-document QuickJS-NG runtime.
//! No host filesystem, sockets, modules, cookies, or privileged callbacks are exposed.
use rquickjs::{Context, Runtime, Value};
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value as Json};
use std::time::{Duration, Instant};

fn tree(el: ElementRef<'_>, depth: usize, budget: &mut usize) -> Json {
    if depth > 48 || *budget == 0 { return json!(null); }
    *budget -= 1;
    let tag = el.value().name();
    if matches!(tag,"script"|"style"|"template"|"svg") { return json!(null); }
    let attrs = el.value().attrs().filter(|(k,_)| matches!(*k,"id"|"class"|"name"|"value"|"type"))
        .collect::<std::collections::BTreeMap<_,_>>();
    let mut children = Vec::new();
    for child in el.children() {
        if *budget == 0 { break; }
        if let Some(e)=ElementRef::wrap(child) { children.push(tree(e,depth+1,budget)); }
        else if let Some(t)=child.value().as_text() { *budget -= 1; children.push(json!(t.to_string())); }
    }
    json!({"tag":tag,"attrs":attrs,"children":children})
}

const BOOTSTRAP: &str = r#"
(() => {
  let dirty=false;
  function node(raw) {
    if (typeof raw === 'string') return raw;
    if (!raw) return '';
    const n={tagName:raw.tag.toUpperCase(), id:raw.attrs.id||'', className:raw.attrs.class||'',
      value:raw.attrs.value||'', children:raw.children.map(node),
      appendChild(child){this.children.push(child);dirty=true;return child;},
      get textContent(){return this.children.map(c=>typeof c==='string'?c:c.textContent).join(' ');},
      set textContent(v){this.children=[String(v)];dirty=true;}
    };
    return n;
  }
  const body=node(globalThis.__asterTree);
  function find(root,test){if(typeof root==='string')return null;if(test(root))return root;
    for(const c of root.children){const hit=find(c,test);if(hit)return hit;}return null;}
  const document={body,
    getElementById(id){return find(body,n=>n.id===String(id));},
    querySelector(s){s=String(s);return find(body,n=>s[0]==='#'?n.id===s.slice(1):s[0]==='.'?n.className.split(/\s+/).includes(s.slice(1)):n.tagName===s.toUpperCase());},
    createElement(tag){return node({tag:String(tag),attrs:{},children:[]});},
    createTextNode(text){return String(text);}
  };
  let title=globalThis.__asterTitle;
  Object.defineProperty(document,'title',{get:()=>title,set:v=>{title=String(v);dirty=true;}});
  globalThis.document=document;
  globalThis.window=globalThis;
  globalThis.__asterResult=()=>JSON.stringify({dirty,title,text:body.textContent});
})();
"#;

pub fn run_inline(html: &str, title: &str) -> Result<Option<(String,String)>,String> {
    let doc=Html::parse_document(html);
    // Conservative CSP handling: skip scripts if any document CSP is declared.
    if doc.select(&Selector::parse("meta[http-equiv]").unwrap()).any(|e|
        e.value().attr("http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-security-policy"))) { return Ok(None); }
    let scripts:Vec<String>=doc.select(&Selector::parse("script:not([src])").unwrap())
        .filter(|s| matches!(s.value().attr("type").unwrap_or("").trim().to_ascii_lowercase().as_str(), ""|"text/javascript"|"application/javascript"))
        .take(16).map(|e|e.text().collect::<String>()).collect();
    if scripts.is_empty() { return Ok(None); }
    if scripts.iter().map(String::len).sum::<usize>() > 256*1024 { return Err("Script budget exceeded".into()); }
    let body=doc.select(&Selector::parse("body").unwrap()).next().ok_or("No document body")?;
    let mut budget=8000;
    let raw=tree(body,0,&mut budget);
    // AUDIT: limit the serialized DOM transferred to the engine.
    if raw.to_string().len()>2*1024*1024{return Err("DOM budget exceeded".into());}
    let runtime=Runtime::new().map_err(|e|e.to_string())?;
    runtime.set_memory_limit(32*1024*1024);
    runtime.set_max_stack_size(512*1024);
    let deadline=Instant::now()+Duration::from_millis(200);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now()>=deadline)));
    let context=Context::full(&runtime).map_err(|e|e.to_string())?;
    context.with(|ctx| {
        let source=format!("globalThis.__asterTree={};globalThis.__asterTitle={};",raw,json!(title));
        ctx.eval::<Value,_>(source.as_bytes()).map_err(|e|e.to_string())?;
        ctx.eval::<Value,_>(BOOTSTRAP.as_bytes()).map_err(|e|e.to_string())?;
        for script in scripts {
            ctx.eval::<Value,_>(script.as_bytes()).map_err(|e|e.to_string())?;
        }
        let result:String=ctx.eval("__asterResult()").map_err(|e|e.to_string())?;
        // AUDIT: cap results before parsing or passing them to FLTK.
        if result.len()>2*1024*1024{return Err("Script result budget exceeded".into());}
        let data:Json=serde_json::from_str(&result).map_err(|e|e.to_string())?;
        if data["dirty"].as_bool()!=Some(true) { return Ok(None); }
        Ok(Some((data["title"].as_str().unwrap_or(title).chars().take(512).collect::<String>().replace('\0',"\u{fffd}"),data["text"].as_str().unwrap_or("").replace('\0',"\u{fffd}"))))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn updates_dom() {
        let html="<p id='message'>Old</p><script>document.getElementById('message').textContent='New';document.title='Changed';</script>";
        let result=run_inline(html,"Original").unwrap().unwrap();
        assert_eq!(result.0,"Changed");assert!(result.1.contains("New"));
    }
    #[test] fn csp_blocks_scripts() {
        assert!(run_inline("<meta http-equiv='Content-Security-Policy' content=\"script-src 'none'\"><script>document.title='Changed'</script>","Original").unwrap().is_none());
    }
    #[test] fn time_limit() {
        assert!(run_inline("<script>while(true){}</script>","Original").is_err());
    }
}
