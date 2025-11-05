mod debug;

use crate::debug::DEBUG_LOGS;
use itertools::Itertools;
use rustyline::DefaultEditor;
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    time::Instant,
};

type Cache = BTreeMap<String, String>;
const CACHE_MAX_SIZE: usize = 10;
const INDEX_MOD_SIZE: usize = 2;

struct Database {
    wal: File,
    metadata_file: File,
    data_files: Vec<(String, String)>,
    cache: Cache,
}

impl Database {
    fn new(wal: File, metadata_file: File) -> Self {
        let mut cache = Cache::new();
        let mut data_files = Vec::new();

        {
            let reader = BufReader::new(&wal);
            for (k, v) in reader.lines().tuples() {
                let k = k.expect("error reading key");
                let v = v.expect("error reading value");
                cache.insert(k, v);
            }
        }

        {
            let reader = BufReader::new(&metadata_file);
            for (log, index) in reader.lines().tuples() {
                let log = log.expect("error reading key");
                let index = index.expect("error reading value");
                data_files.push((log, index));
            }
        }

        Database {
            wal,
            cache,
            metadata_file,
            data_files,
        }
    }

    pub fn upsert(&mut self, key: &String, value: &String) {
        writeln!(self.wal, "{}\n{}", key, value).expect("failed to save");
        self.cache.insert(key.clone(), value.clone());
        dbglog!("cache size: {}", self.cache.len());
        if self.cache.len() >= CACHE_MAX_SIZE {
            dbglog!("flushing!");
            self.flush_cache();
        }
    }

    pub fn get(&mut self, key: &String) -> Option<String> {
        if let Some(value) = self.cache.get(key) {
            Some(value.clone())
        } else {
            dbglog!("entry not found in memory, checking logs");
            for (log, index) in self.data_files.iter().rev() {
                dbglog!("log: {}, index: {}", log, index);
                // read index file to build array
                let (block_start, block_size) = Database::get_block_boundaries(index, key);
                dbglog!("block boundaries ({},{})", block_start, block_size);

                // open actual file, seek to start of the block
                let mut file_to_scan = OpenOptions::new()
                    .read(true)
                    .open(log)
                    .expect("failed to open log file");

                file_to_scan
                    .seek(SeekFrom::Start(block_start))
                    .expect("failed to seek");

                let block = file_to_scan.take(block_size);

                let reader = BufReader::new(block);
                for (k, v) in reader.lines().tuples() {
                    let k = k.expect("error reading key");
                    let v = v.expect("error reading value");
                    if k == *key {
                        return Some(v);
                    }
                }
            }
            None
        }
    }

    fn get_block_boundaries(index_file: &str, key: &String) -> (u64, u64) {
        let file = OpenOptions::new()
            .read(true)
            .open(index_file)
            .expect("failed to open index file");

        let reader = BufReader::new(file);
        let arr: Vec<(String, u64)> = reader
            .lines()
            .tuples()
            .map(|(k, o)| {
                let k = k.expect("error reading key");
                let o = o.expect("error reading offset");
                let offset: u64 = o.parse().expect("failed to read int");
                (k, offset)
            })
            .collect();

        let mut l = 0;
        let mut r = arr.len();
        let mut block_start = 0;
        let mut block_end = u64::MAX;
        while r - l > 1 {
            let mid = l + ((r - l) / 2);
            let (arr_key, offset) = &arr[mid];
            if arr_key > key {
                r = mid;
                block_end = *offset;
            } else {
                l = mid;
                block_start = *offset;
            }
        }

        (block_start, block_end.saturating_sub(block_start))
    }

    fn flush_cache(&mut self) {
        // we move our entries into a new log
        let entry_number = self.data_files.len();
        let home = std::env::var("HOME").expect("HOME not set");
        let log_path = PathBuf::from(&home).join(format!(".{}.txt", entry_number));
        let index_path = PathBuf::from(&home).join(format!(".{}index.txt", entry_number));

        let mut new_log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&log_path)
            .expect("failed to open file");

        let mut new_index_file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&index_path)
            .expect("failed to open file");

        let mut file_offset = 0;
        for (idx, (key, value)) in self.cache.iter().enumerate() {
            if idx % INDEX_MOD_SIZE == 0 {
                writeln!(new_index_file, "{}\n{}", key, file_offset)
                    .expect("failed to save to sparse index");
            }
            let entry = format!("{}\n{}\n", key, value);
            let bytes_written = new_log_file
                .write(entry.as_bytes())
                .expect("failed to write to log file");

            file_offset += bytes_written;
        }

        writeln!(
            self.metadata_file,
            "{}\n{}",
            log_path.display(),
            index_path.display()
        )
        .expect("failed to save");
        self.data_files.push((
            log_path.display().to_string(),
            index_path.display().to_string(),
        ));
        self.cache.clear();
        self.wal.set_len(0).expect("failed to clear wal");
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
    let wal_path = PathBuf::from(&home).join(".lsm_database.txt");
    let metadata_path = PathBuf::from(&home).join(".lsm_metadata.txt");
    let mut rl = DefaultEditor::new().unwrap();

    let wal_file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(&wal_path)
        .expect("failed to open file");

    let metadata_file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(&metadata_path)
        .expect("failed to open file");

    let mut db = Database::new(wal_file, metadata_file);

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
