#![windows_subsystem = "windows"]
mod conversion;
mod frame;
mod runtime;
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
    Inspected(Result<Input, String>),
    Ui(String),
    Progress(u8,String),
    Result(Result<(PathBuf,Value), String>),
}
fn smoke() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--ui-check")
}
fn main() {
    if let Err(e) = start() {
        if smoke() || env::args_os().nth(1).is_some_and(|x|x=="--verify-portable") {
            eprintln!("{e}");
            std::process::exit(7)
        }
        rfd::MessageDialog::new()
            .set_title("JBM Armour Converter")
            .set_description(e.to_string())
            .show();
    }
}
fn start() -> Result<(), Box<dyn std::error::Error>> {
    let root = runtime::prepare()?;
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
    if let Some(source)=env::args_os().nth(1).filter(|a|a=="--verify-portable").and_then(|_|env::args_os().nth(2)) {
        let item=inspect(&root,PathBuf::from(source))?;
        let selection=item.selection();
        let ids:Vec<_>=selection["batch"]["items"].as_array().into_iter().flatten()
            .filter(|r|r["convert"]==true).map(|r|r["id"].as_str().unwrap().to_owned()).collect();
        let all=env::args_os().any(|a|a=="--rigid");
        let legs=env::args_os().any(|a|a=="--rigid-legs");
        let mut rigid:Vec<_>=selection["batch"]["items"].as_array().into_iter().flatten()
            .filter(|r|r["convert"]==true && ((r["slot"]=="Legs" && (all||legs)) || (r["slot"]=="Torso" && all)))
            .map(|r|r["id"].as_str().unwrap().to_owned()).collect();
        if all && selection["batch"].is_null(){rigid.push("single".to_string())}
        let (zip,pairs)=convert(&root,&item,"Vanilla","MeshOnly",&ids,"",&rigid,|_,_|{})?;
        fs::write(root.join(".work/self-test.json"),serde_json::to_vec(&json!({"zip":zip,"pairs":pairs,"selected":ids.len()}))?)?;
        return Ok(());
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
        .with_visible(false)
        .with_inner_size(LogicalSize::new(1032., 720.))
        .with_min_inner_size(LogicalSize::new(790., 600.))
        .with_theme(Some(Theme::Dark))
        .build(&event_loop)?;
    frame::blend(&window);
    let drag = event_loop.create_proxy();
    let ui = event_loop.create_proxy();
    let mut context = WebContext::new(Some(root.join(".work/desktop/webview")));
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color(frame::INK)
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
            Event::UserEvent(Message::Progress(percent,text))=>send(json!({"state":"progress","percent":percent,"text":text})),
            Event::UserEvent(Message::Result(res))=>{
                busy=false;
                match res{
                    Ok((zip,pairs))=>{
                        send(json!({"state":"done","pairs":pairs,"text":zip.file_name().unwrap().to_string_lossy()}));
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
                busy=true;send(json!({"state":"scanning"}));
                let (dir,events)=(root.clone(),proxy.clone());
                thread::spawn(move||{
                    let res=std::panic::catch_unwind(||inspect(&dir,file)).unwrap_or_else(|_|Err("The scanner stopped. Check the input.".into()));
                    let _=events.send_event(Message::Inspected(res));
                });
            }
            Event::UserEvent(Message::Inspected(res))=>{
                busy=false;
                match res{Ok(item)=>{send(item.selection());input=Some(item);},Err(msg)=>error(&msg)}
            }
            Event::UserEvent(Message::Ui(msg)) if !busy=>{
                match msg.as_str(){
                    "ui-pass" if smoke()=>*flow=ControlFlow::Exit,
                    why if smoke() && why.starts_with("ui-fail")=>{let _=fs::write(root.join(".work/desktop/ui-error.txt"),why);std::process::exit(9)},
                    "ready" if smoke()=>{
                        let _=web.evaluate_script("smokeTest()");
                    },
                    "ready"=>{
                        window.set_visible(true);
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
                        if let Some(request)=msg.strip_prefix("convert/"){
                            let Ok((body,mode,ids,url,rigid))=serde_json::from_str::<(String,String,Vec<String>,String,Vec<String>)>(request) else{error("Invalid conversion options.");return};
                            let Some(item)=input.clone() else{return};
                            if let Err(why)=item.check(&body,&mode){error(&why);return}
                            let (dir,events)=(root.clone(),proxy.clone());
                            output=None;busy=true;send(json!({"state":"busy"}));
                            thread::spawn(move||{
                                let res=std::panic::catch_unwind(||convert(&dir,&item,&body,&mode,&ids,&url,&rigid,|pct,label|{
                                    let _=events.send_event(Message::Progress(pct,label.to_owned()));
                                }))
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
