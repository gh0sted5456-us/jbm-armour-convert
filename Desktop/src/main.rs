#![windows_subsystem = "windows"]
mod conversion;
use conversion::{Input, convert, inspect};
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::windows::{IconExtWindows, WindowBuilderExtWindows},
    window::{Icon, Theme, WindowBuilder},
};
use wry::{DragDropEvent, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

enum Message {
    Drop(Vec<PathBuf>),
    Highlight(bool),
    Ui(String),
    Result(Result<PathBuf, String>),
}
fn smoke() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--ui-check")
}
fn main() {
    if let Err(e) = start() {
        if smoke() {
            std::process::exit(7)
        }
        rfd::MessageDialog::new()
            .set_title("JBM Armour Converter")
            .set_description(e.to_string())
            .show();
    }
}
fn start() -> Result<(), Box<dyn std::error::Error>> {
    let root = env::current_exe()?.parent().unwrap().to_path_buf();
    if !root.starts_with("F:/") || !root.join("Desktop/Convert.ps1").is_file() {
        return Err("Keep this preview inside the converter project on F:.".into());
    }
    for (name, dir) in [
        ("TEMP", "tmp"),
        ("TMP", "tmp"),
        ("TMPDIR", "tmp"),
        ("LOCALAPPDATA", "app"),
        ("APPDATA", "app"),
        ("WEBVIEW2_USER_DATA_FOLDER", "desktop/webview"),
    ] {
        let p = root.join(".work").join(dir);
        fs::create_dir_all(&p)?;
        // Before any threads or window runtime are created.
        unsafe { env::set_var(name, p) };
    }
    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("JBM Armour Converter")
        .with_window_icon(Some(Icon::from_resource(
            101,
            Some(tao::dpi::PhysicalSize::new(32, 32)),
        )?))
        .with_taskbar_icon(Some(Icon::from_resource(
            101,
            Some(tao::dpi::PhysicalSize::new(64, 64)),
        )?))
        .with_visible(!smoke())
        .with_inner_size(LogicalSize::new(560., 665.))
        .with_min_inner_size(LogicalSize::new(450., 520.))
        .with_theme(Some(Theme::Dark))
        .build(&event_loop)?;
    let drag = event_loop.create_proxy();
    let ui = event_loop.create_proxy();
    let mut context = WebContext::new(Some(root.join(".work/desktop/webview")));
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color((17, 22, 26, 255))
        .with_devtools(false)
        .with_default_context_menus(false)
        .with_navigation_handler(|url| url == "about:blank" || url.starts_with("data:text/html"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_html(
            include_str!("../index.html").replace("<!--crest-->", include_str!("../crest.svg")),
        )
        .with_drag_drop_handler(move |e| {
            let msg = match e {
                DragDropEvent::Enter { .. } => Message::Highlight(true),
                DragDropEvent::Leave => Message::Highlight(false),
                DragDropEvent::Drop { paths, .. } => Message::Drop(paths),
                _ => return true,
            };
            let _ = drag.send_event(msg);
            true
        })
        .with_ipc_handler(move |r| {
            let _ = ui.send_event(Message::Ui(r.into_body()));
        })
        .build(&window)?;
    let proxy = event_loop.create_proxy();
    if smoke() {
        thread::spawn(|| {
            thread::sleep(std::time::Duration::from_secs(18));
            std::process::exit(8);
        });
    }
    let mut input: Option<Input> = None;
    let mut output = None;
    let mut busy = false;
    let mut queued = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    event_loop.run(move |event,_,flow|{
        *flow=ControlFlow::Wait;
        let send=|value:Value|{let _=web.evaluate_script(&format!("update({value})"));};
        let error=|msg:&str|send(json!({"state":"error","text":msg}));
        match event {
            Event::WindowEvent{event:WindowEvent::CloseRequested,..}=>{
                if busy { send(json!({"state":"wait"})); } else {*flow=ControlFlow::Exit;}
            }
            Event::UserEvent(Message::Result(res))=>{
                busy=false;
                match res{
                    Ok(zip)=>{
                        send(json!({"state":"done","text":zip.file_name().unwrap().to_string_lossy()}));
                        output=Some(zip);
                    },
                    Err(msg)=>error(&msg)
                }
            }
            Event::UserEvent(Message::Highlight(on)) if !busy=>send(json!({"state":"over","on":on})),
            Event::UserEvent(Message::Drop(mut paths)) if !busy=>{
                if paths.len()==1 && paths[0].extension().is_some_and(|e|e.eq_ignore_ascii_case("txt")){
                    let Some(item)=input.as_mut() else{error("Drop an armour mod before adding a license.");return};
                    match item.set_license(&root,Some(paths.remove(0))){
                        Ok(())=>{output=None;send(item.selection());},
                        Err(msg)=>error(&msg)
                    }
                    return
                }
                input=None; output=None;
                send(json!({"state":"clear"}));
                if paths.len()!=1 {error("Drop one armour mod at a time.");return}
                let file=paths.remove(0);
                if file.file_name().unwrap_or_default().to_string_lossy().ends_with(".jbm-source.json"){
                    match conversion::import(&root,&file){
                        Ok(())=>send(json!({"state":"sources","enabled":true,"installed":true})),
                        Err(msg)=>error(&msg)
                    }
                    return
                }
                match inspect(&root,file){
                    Ok(item)=>{send(item.selection());input=Some(item);},
                    Err(msg)=>error(&msg)
                }
            }
            Event::UserEvent(Message::Ui(msg)) if !busy=>{
                match msg.as_str(){
                    "ui-pass" if smoke()=>*flow=ControlFlow::Exit,
                    why if smoke() && why.starts_with("ui-fail")=>{let _=fs::write(root.join(".work/desktop/ui-error.txt"),why);std::process::exit(9)},
                    "ready" if smoke()=>{
                        let _=web.evaluate_script(r#"(()=>{
                            let ok=el('rbbb').hidden&&selected('body')==='Vanilla'&&el('go').disabled;
                            let report=[ok,document.body.scrollHeight,innerHeight];update({state:'picked',body:'Vanilla',full:true,name:'Fighter Torso',file:'TikoMods.zip',files:[{name:'LICENSE.md',custom:false},{name:'Author.txt',custom:true}]});
                            ok=ok&&!el('go').disabled&&!el('rig').hidden;
                            el("review").click();
                            ok=ok&&el("sheet").open&&el("docs").children.length===2&&!el("remove-license").hidden;
                            el("sheet").close();
                            report.push(ok);radio('Standalone').click();
                            ok=ok&&selected('mode')==='Standalone'&&document.body.scrollHeight<=innerHeight+1;
                            report.push(ok,document.body.scrollHeight,innerHeight);update({state:'clear'});
                            update({state:'picked',name:'TikoMods armour collection',body:'Vanilla',full:true,batch:{eligible:2,wearables:3,modules:2,items:[{name:'Legs',slot:'Legs',module:'Metal',convert:true},{name:'Plate',slot:'Torso',module:'Metal',convert:true},{name:'Helm',slot:'Head',module:'Metal',convert:false}]}});
                            el('inventory').click();
                            ok=ok&&el('collection').open&&el('pieces').children.length===3&&el('go').textContent==='Convert 2 items';
                            el('dismiss').click();
                            radio('Standalone').click();
                            ok=ok&&outputMode()==='MeshOnly'&&!el('keep').hidden&&document.body.scrollHeight<=innerHeight+1;
                            el('meshOnly').click();
                            ok=ok&&outputMode()==='Standalone';
                            radio('AddOn').click();
                            ok=ok&&outputMode()==='AddOn'&&el('keep').hidden;
                            update({state:'clear'});update({state:'sources',enabled:true});
                            update({state:'picked',body:'RBBB',full:true,name:'Steel Armour chest',file:'Steel.utoc'});
                            ok=ok&&!el('rbbb').hidden&&radio('RBBB').checked&&radio('AddOn').disabled&&!el('go').disabled;
                            native(ok?'ui-pass':'ui-fail '+JSON.stringify([...report,el('rbbb').hidden,radio('RBBB').checked,radio('AddOn').disabled,el('go').disabled]));
                        })()"#);
                    },
                    "ready"=>{
                        send(json!({"state":"sources","enabled":conversion::enabled(&root)}));
                        if !queued.is_empty(){let _=proxy.send_event(Message::Drop(std::mem::take(&mut queued)));}
                    },
                    "license"|"remove-license"=>{
                        let Some(item)=input.as_mut() else{return};
                        let file=if msg=="license"{
                            let chosen=rfd::FileDialog::new().set_parent(&window).add_filter("Modder license",&["txt"]).pick_file();
                            if chosen.is_none(){return}
                            chosen
                        }else{None};
                        match item.set_license(&root,file){
                            Ok(())=>{output=None;send(item.selection());},
                            Err(msg)=>error(&msg)
                        }
                    }
                    "pick"|"folder"=>{
                        let picker=rfd::FileDialog::new().set_parent(&window);
                        let selected=if msg=="pick" {picker.add_filter("Armour mods",&["zip","pak","utoc","ucas","json"]).pick_file()}else{picker.pick_folder()};
                        if let Some(file)=selected { let _=proxy.send_event(Message::Drop(vec![file])); }
                    }
                    "clear"=>{input=None;output=None;send(json!({"state":"clear"}));},
                    "open"=>{
                        if let Some(ref zip)=output{
                            if let Some(dir)=zip.parent(){
                                let explorer=PathBuf::from(env::var_os("SystemRoot").unwrap_or_default()).join("explorer.exe");
                                if std::process::Command::new(explorer).arg(dir).spawn().is_err(){error("Unable to open the output folder.")}
                            }
                        }
                    }
                    _=>{
                        if let Some((body,mode))=msg.strip_prefix("convert/").and_then(|s|s.split_once('/')){
                            let Some(item)=input.clone() else{return};
                            if let Err(why)=item.check(body,mode){error(&why);return}
                            let (dir,body,mode,events)=(root.clone(),body.to_owned(),mode.to_owned(),proxy.clone());
                            output=None;busy=true;send(json!({"state":"busy"}));
                            thread::spawn(move||{
                                let res=std::panic::catch_unwind(||convert(&dir,&item,&body,&mode))
                                    .unwrap_or_else(|_|Err("The worker stopped. No ZIP was verified.".into()));
                                let _=events.send_event(Message::Result(res));
                            });
                        }
                    }
                }
            }
            _=>{}
        }
    })
}
