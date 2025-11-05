mod debug;

use crate::debug::DEBUG_LOGS;
use itertools::Itertools;
use rev_lines::RevLines;
use rustyline::DefaultEditor;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Seek, Write},
    path::PathBuf,
    time::Instant,
};

type Cache = HashMap<String, String>;

struct Database {
    file: File,
    cache: Cache,
}

impl Database {
    fn new(file: File) -> Self {
        let mut cache = Cache::new();
        let reader = BufReader::new(&file);
        for (k, v) in reader.lines().tuples() {
            let k = k.expect("error reading key");
            let v = v.expect("error reading value");
            cache.insert(k, v);
        }
        Database { file, cache }
    }

    pub fn upsert(&mut self, key: &String, value: &String) {
        writeln!(self.file, "{}\n{}", key, value).expect("failed to save");
        self.cache.insert(key.clone(), value.clone());
    }

    pub fn get(&mut self, key: &String) -> Option<&String> {
        self.cache.get(key)
    }
}

enum Command {
    Upsert { key: String, value: String },
    Get { key: String },
    Quit,
}

fn read_user_input(rl: &mut DefaultEditor) -> Option<Command> {
    match rl.readline("> ") {
        Ok(line) => {
            let line = line.trim();

            if let Some(arg) = line.strip_prefix("get ") {
                if arg.contains(" ") {
                    return None;
                }
                Some(Command::Get {
                    key: arg.to_string(),
                })
            } else if let Some(kv) = line.strip_prefix("set ") {
                let mut parts = kv.splitn(2, " ");
                let key = parts.next()?.trim();
                let value = parts.next()?.trim();

                if key.is_empty() || value.is_empty() {
                    None
                } else {
                    Some(Command::Upsert {
                        key: key.to_string(),
                        value: value.to_string(),
                    })
                }
            } else {
                None
            }
        }
        Err(_) => Some(Command::Quit),
    }
}

fn main() {
    // set up custom debugging macro
    let debug_enable = std::env::var("DEBUG").is_ok();
    println!("debug: {}", debug_enable);
    debug::set_debug_logs(debug_enable);

    let home = std::env::var("HOME").expect("HOME not set");
    let path = PathBuf::from(home).join(".lsm_database.txt");
    let mut rl = DefaultEditor::new().unwrap();

    let db_file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(&path)
        .expect("failed to open file");

    let mut db = Database::new(db_file);

    loop {
        let command = read_user_input(&mut rl);
        match command {
            Some(Command::Upsert { key, value }) => {
                let start = Instant::now();

                db.upsert(&key, &value);

                dbglog!("insert took {:.2?} seconds", start.elapsed());
            }
            Some(Command::Get { key }) => {
                let start = Instant::now();

                if let Some(value) = db.get(&key) {
                    println!("{} EQUALS {}", key, value);
                } else {
                    println!("NO ENTRY FOR {}", key);
                }

                dbglog!("read took {:.2?} seconds", start.elapsed());
            }
            Some(Command::Quit) => {
                break;
            }
            None => {
                // print usage
            }
        }
    }
}
