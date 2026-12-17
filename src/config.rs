use std::path::PathBuf;

pub struct Config {
    pub root: PathBuf,
    pub listen: String,
}

impl Config {
    pub fn parse() -> Result<Self, String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut data: Option<PathBuf> = None;
        let mut listen = "127.0.0.1:3001".to_string();
        let mut index = 0;
        while index < args.len() {
            let arg = &args[index];
            match arg.as_str() {
                "-d" | "--data" => {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        return Err(format!("{arg} requires a folder path"));
                    };
                    if data.is_some() {
                        return Err("only one -d/--data folder is allowed".to_string());
                    }
                    data = Some(PathBuf::from(value));
                }
                "-l" | "--listen" => {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        return Err(format!("{arg} requires an address like 127.0.0.1:3001"));
                    };
                    listen = value.clone();
                }
                "-h" | "--help" => {
                    println!("filemanager [-d|--data FOLDER] [-l|--listen ADDR]");
                    println!("  -d, --data FOLDER  folder to expose (default: current directory)");
                    println!("  -l, --listen ADDR  listen address (default: 127.0.0.1:3001)");
                    std::process::exit(0);
                }
                other => {
                    if let Some(value) = other
                        .strip_prefix("--data=")
                        .or_else(|| other.strip_prefix("-d="))
                    {
                        if data.is_some() {
                            return Err("only one -d/--data folder is allowed".to_string());
                        }
                        data = Some(PathBuf::from(value));
                    } else if let Some(value) = other
                        .strip_prefix("--listen=")
                        .or_else(|| other.strip_prefix("-l="))
                    {
                        listen = value.to_string();
                    } else {
                        return Err(format!("unknown argument: {other}"));
                    }
                }
            }
            index += 1;
        }

        let path = data.unwrap_or_else(|| PathBuf::from("."));
        let root = std::fs::canonicalize(&path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is not a folder", root.display()));
        }
        Ok(Self { root, listen })
    }
}
