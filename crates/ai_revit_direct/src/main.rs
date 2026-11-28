use std::path::PathBuf;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Core's bounded native Serde/history validation can exceed the default
    // Windows stack. This private worker changes no system/global setting.
    let worker = std::thread::Builder::new()
        .name("ai-revit-direct".into())
        .stack_size(16 << 20)
        .spawn(move || run(args));
    let result = match worker {
        Ok(worker) => worker
            .join()
            .unwrap_or_else(|_| Err("headless worker panicked".into())),
        Err(error) => Err(error.to_string()),
    };
    match result {
        Ok(value) => println!("{}", value),
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({"status":"failed","error":error,"engineering_approval":false})
            );
            std::process::exit(1);
        }
    }
}

fn run(args: Vec<std::ffi::OsString>) -> Result<serde_json::Value, String> {
    let command = args.first().and_then(|s|s.to_str()).ok_or("usage: ai-revit-direct run request.json --output new-directory [--source-manifest manifest.json]")?;
    if command == "inspect" && args.len() == 2 {
        return ai_revit_direct::inspect_project(&PathBuf::from(&args[1]));
    }
    if command == "emit-km" && args.len() == 4 {
        let action = args[1].to_str().ok_or("invalid authoring action")?;
        let request = ai_revit_direct::km_authoring::emit(&PathBuf::from(&args[2]), action)?;
        let path = ai_revit_direct::file_io::absolute(&PathBuf::from(&args[3]))?;
        ai_revit_direct::file_io::write_new(&path, &ai_revit_direct::json_bytes(&request)?)?;
        return Ok(
            serde_json::json!({"status":"synthetic_KM_request_created","path":path,"action":action,"input_written":false}),
        );
    }
    if command == "emit-demo" && args.len() == 3 {
        let variant = args[1].to_str().ok_or("invalid demo variant")?;
        let request = ai_revit_direct::sample::demo_request(variant)?;
        let path = ai_revit_direct::file_io::absolute(&PathBuf::from(&args[2]))?;
        ai_revit_direct::file_io::write_new(&path, &ai_revit_direct::json_bytes(&request)?)?;
        return Ok(
            serde_json::json!({"status":"synthetic_request_created","path":path,"variant":variant}),
        );
    }
    if command != "run" || !(args.len() == 4 || args.len() == 6) || args[2] != "--output" {
        return Err("usage: ai-revit-direct run request.json --output new-directory [--source-manifest manifest.json]; inspect project.native.json; emit-demo before|after|height request.json".into());
    }
    let manifest = if args.len() == 6 {
        if args[4] != "--source-manifest" {
            return Err("unknown option".into());
        }
        Some(PathBuf::from(&args[5]))
    } else {
        None
    };
    ai_revit_direct::execute_request(
        &PathBuf::from(&args[1]),
        &PathBuf::from(&args[3]),
        manifest.as_deref(),
    )
}
