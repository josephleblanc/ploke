use std::{
    env, fs,
    net::TcpListener,
    path::PathBuf,
    process::{Command, ExitCode},
    time::Duration,
};

use ploke_sandbox_ipc::{IpcError, Pong, preview_ping_path, send_plain_http_ping, serve_http_once};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = take_command(&mut args) else {
        print_usage();
        return Ok(());
    };

    match command.as_str() {
        "serve" => run_serve(args),
        "ping" => run_ping(args),
        "curl-ping" => run_curl_ping(args),
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        other => Err(format!("unknown command {other:?}").into()),
    }
}

fn run_serve(mut args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let bind = take_value(&mut args, "--bind").unwrap_or_else(|| "0.0.0.0:3000".to_string());
    let server_id = take_value(&mut args, "--server-id")
        .or_else(|| env::var("DAYTONA_SANDBOX_ID").ok())
        .or_else(|| env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "sandbox".to_string());
    let ready_file = take_value(&mut args, "--ready-file").map(PathBuf::from);
    let once = take_bool(&mut args, "--once");
    reject_unknown(args)?;

    let listener = TcpListener::bind(&bind)?;
    let local_addr = listener.local_addr()?;
    if let Some(path) = ready_file {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, format!("{local_addr}\n"))?;
    }
    println!("listening protocol=ploke-sandbox-ipc/1 addr={local_addr} server_id={server_id}");

    if once {
        serve_http_once(&listener, &server_id)?;
    } else {
        loop {
            if let Err(err) = serve_http_once(&listener, &server_id) {
                eprintln!("request error: {err}");
            }
        }
    }
    Ok(())
}

fn run_ping(mut args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let connect = required_value(&mut args, "--connect")?;
    let run_id = take_value(&mut args, "--run-id").unwrap_or_else(|| "manual-run".to_string());
    let payload = take_value(&mut args, "--payload").unwrap_or_else(|| "hello".to_string());
    let timeout = timeout(&mut args)?;
    reject_unknown(args)?;

    let pong = send_plain_http_ping(&connect, &run_id, &payload, timeout)?;
    print_pong(&pong);
    Ok(())
}

fn run_curl_ping(mut args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let base_url = required_value(&mut args, "--url")?;
    let run_id = take_value(&mut args, "--run-id").unwrap_or_else(|| "manual-run".to_string());
    let payload = take_value(&mut args, "--payload").unwrap_or_else(|| "hello".to_string());
    let headers = take_repeated_values(&mut args, "--header");
    let timeout = timeout(&mut args)?;
    reject_unknown(args)?;

    let url = preview_ping_path(&base_url, &run_id, &payload)?;
    let mut command = Command::new("curl");
    command
        .arg("--fail")
        .arg("--silent")
        .arg("--show-error")
        .arg("--max-time")
        .arg(timeout.as_secs().max(1).to_string())
        .arg("-H")
        .arg("X-Daytona-Skip-Preview-Warning: true");
    for header in headers {
        command.arg("-H").arg(header);
    }
    command.arg(url);

    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "curl failed with status {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let body = String::from_utf8(output.stdout)?;
    let pong = ploke_sandbox_ipc::parse_response(&body)
        .map_err(|err| IpcError::InvalidResponse(format!("curl body: {err}")))?;
    print_pong(&pong);
    Ok(())
}

fn timeout(args: &mut Vec<String>) -> Result<Duration, Box<dyn std::error::Error>> {
    let millis = take_value(args, "--timeout-ms")
        .unwrap_or_else(|| "5000".to_string())
        .parse::<u64>()?;
    Ok(Duration::from_millis(millis))
}

fn print_pong(pong: &Pong) {
    println!(
        "pong server_id={} run_id={} payload={}",
        pong.server_id, pong.run_id, pong.payload
    );
}

fn take_command(args: &mut Vec<String>) -> Option<String> {
    if args.is_empty() {
        None
    } else {
        Some(args.remove(0))
    }
}

fn required_value(args: &mut Vec<String>, flag: &'static str) -> Result<String, String> {
    take_value(args, flag).ok_or_else(|| format!("missing required {flag}"))
}

fn take_value(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let index = args.iter().position(|arg| arg == flag)?;
    args.remove(index);
    if index >= args.len() {
        return None;
    }
    Some(args.remove(index))
}

fn take_repeated_values(args: &mut Vec<String>, flag: &str) -> Vec<String> {
    let mut values = Vec::new();
    while let Some(value) = take_value(args, flag) {
        values.push(value);
    }
    values
}

fn take_bool(args: &mut Vec<String>, flag: &str) -> bool {
    let Some(index) = args.iter().position(|arg| arg == flag) else {
        return false;
    };
    args.remove(index);
    true
}

fn reject_unknown(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(format!("unknown arguments: {}", args.join(" ")).into())
    }
}

fn print_usage() {
    eprintln!(
        "\
ploke-sandbox-ipc

Commands:
  serve     --bind ADDR --server-id ID [--ready-file PATH] [--once]
  ping      --connect HOST:PORT [--run-id ID] [--payload TOKEN] [--timeout-ms N]
  curl-ping --url URL [--header 'Name: value'] [--run-id ID] [--payload TOKEN] [--timeout-ms N]

Tokens may contain ASCII letters, digits, '.', '_', and '-'.
"
    );
}
