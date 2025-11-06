mod debug;

use crate::debug::DEBUG_LOGS;
use chrono::prelude::*;
use itertools::Itertools;
use rustyline::DefaultEditor;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Instant,
};

type Cache = BTreeMap<String, String>;
const CACHE_MAX_SIZE: usize = 10;
const INDEX_MOD_SIZE: usize = 2;
const MAX_FILES: usize = 2;

struct Database {
    wal: File,
    metadata_file: FileWithPath,
    data_dir: PathBuf,
    data_files: Vec<(String, String)>,
    cache: Cache,
}

struct FileWithPath {
    file: File,
    path: PathBuf,
}

impl Database {
    fn new(wal: File, metadata_file: FileWithPath, data_dir: PathBuf) -> Self {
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
            let reader = BufReader::new(&metadata_file.file);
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
            data_dir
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

        if self.data_files.len() > MAX_FILES {
            dbglog!("compaction!");
            self.trigger_compaction();
            dbglog!("data_files: {:?}", self.data_files);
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

    fn get_new_data_files(&mut self) -> (FileWithPath, FileWithPath) {
        // we move our entries into a new log
        let entry_number = Utc::now().to_string();
        let log_path = self.data_dir.join(format!(".{}.txt", entry_number));
        let index_path = self.data_dir.join(format!(".{}index.txt", entry_number));

        let new_log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&log_path)
            .expect("failed to open file");

        let new_index_file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&index_path)
            .expect("failed to open file");

        return (
            FileWithPath {
                file: new_log_file,
                path: log_path,
            },
            FileWithPath {
                file: new_index_file,
                path: index_path,
            },
        );
    }

    fn flush_cache(&mut self) {
        let (mut new_log_file, mut new_index_file) = self.get_new_data_files();

        self.write_file(&mut new_log_file.file, &mut new_index_file.file, 0);

        writeln!(
            self.metadata_file.file,
            "{}\n{}",
            new_log_file.path.display(),
            new_index_file.path.display()
        )
        .expect("failed to save");

        self.data_files.push((
            new_log_file.path.display().to_string(),
            new_index_file.path.display().to_string(),
        ));
        self.cache.clear();
        self.wal.set_len(0).expect("failed to clear wal");
    }

    fn write_file(
        &mut self,
        log_file: &mut File,
        index_file: &mut File,
        mut file_offset: usize,
    ) -> usize {
        for (idx, (key, value)) in self.cache.iter().enumerate() {
            file_offset += self.write_entry(log_file, index_file, key, value, file_offset, idx)
        }

        file_offset
    }

    fn write_entry(
        &self,
        log_file: &mut File,
        index_file: &mut File,
        key: &String,
        value: &String,
        mut file_offset: usize,
        item_idx: usize,
    ) -> usize {
        if item_idx % INDEX_MOD_SIZE == 0 {
            writeln!(index_file, "{}\n{}", key, file_offset)
                .expect("failed to save to sparse index");
        }
        let entry = format!("{}\n{}\n", key, value);
        let bytes_written = log_file
            .write(entry.as_bytes())
            .expect("failed to write to log file");

        file_offset += bytes_written;

        file_offset
    }

    fn trigger_compaction(&mut self) {
        let (mut log_file, mut index_file) = self.get_new_data_files();
        dbglog!("new compacted file created!");
        self.compact_logs(&mut log_file.file, &mut index_file.file);
        dbglog!("compacted file made!");
        self.rewrite_metadata(Vec::new(), &log_file.path, &index_file.path);
        dbglog!("metadata file updated!");
        self.cleanup_files();
        dbglog!("files are now deleted");
    }

    fn cleanup_files(&self) {
        let mut keep = HashSet::new();
        for (f, i) in &self.data_files {
            if let Some(name) = Path::new(f).file_name() {
                keep.insert(name.to_os_string());
            }
            if let Some(name) = Path::new(i).file_name() {
                keep.insert(name.to_os_string());
            }
        }

        for entry in fs::read_dir(&self.data_dir).expect("failed to read dir") {
            let entry = entry.unwrap();
            let path: PathBuf = entry.path();

            // Only consider regular files (skip subdirs/symlinks if any appear)
            if path.is_file() {
                if let Some(name) = path.file_name() {
                    if !keep.contains(&name.to_os_string()) {
                        dbglog!("Deleting: {}", path.display());
                        fs::remove_file(&path).expect("failed to delete file");
                    }
                }
            }
        }
    }

    fn rewrite_metadata(
        &mut self,
        prev_files: Vec<(String, String)>,
        compacted_file: &PathBuf,
        compacted_idx: &PathBuf,
    ) {
        self.data_files.clear();
        let tmp_path = self.metadata_file.path.with_extension("tmp");
        let mut tmp_metadata_file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&tmp_path)
            .expect("failed to open file");

        for (prev_file, prev_idx) in prev_files {
            writeln!(
                tmp_metadata_file,
                "{}\n{}",
                prev_file,
                prev_idx
            )
            .expect("failed to save");

            self.data_files.push((prev_file, prev_idx));
        }

        writeln!(
            tmp_metadata_file,
            "{}\n{}",
            compacted_file.display(),
            compacted_idx.display()
        )
        .expect("failed to save");
        self.data_files.push((compacted_file.display().to_string(), compacted_idx.display().to_string()));

        fs::rename(&tmp_path, &self.metadata_file.path).expect("failed to rename?");
    }

    fn compact_logs(&mut self, log_file: &mut File, index_file: &mut File) {
        let mut readers = Vec::with_capacity(self.data_files.len());
        dbglog!("trying to open {:?}", self.data_files);
        for (f, _index) in self.data_files.iter() {
            let file = OpenOptions::new()
                .read(true)
                .open(f)
                .expect("failed to open file");

            readers.push(BufReader::new(file).lines());
        }

        let mut heap: BinaryHeap<(Reverse<String>, usize, String)> = BinaryHeap::new();

        for (i, r) in readers.iter_mut().enumerate() {
            if let Some(key) = r.next() {
                let value = r.next().expect("couldnt read value");

                let key = key.expect("failed to read key");
                let value = value.expect("failed to read key");
                heap.push((Reverse(key), i, value));
            }
        }

        let mut file_offset = 0;
        let mut item_idx = 0;

        while let Some((Reverse(key), idx, value)) = heap.pop() {
            let mut advance_list = vec![idx];

            loop {
                let same_key = match heap.peek() {
                    Some((Reverse(k), _, _)) => k == &key,
                    None => false,
                };
                if !same_key {
                    break;
                }

                let (_, idx_to_advance, _) = heap.pop().unwrap();
                advance_list.push(idx_to_advance);
            }

            file_offset =
                self.write_entry(log_file, index_file, &key, &value, file_offset, item_idx);
            item_idx += 1;
            dbglog!("writing {} {}", key, value);

            for file_idx in advance_list {
                if let Some(key) = readers[file_idx].next() {
                    let value = readers[file_idx].next().expect("couldnt read value");

                    let key = key.expect("failed to read key");
                    let value = value.expect("failed to read key");
                    heap.push((Reverse(key), file_idx, value));
                }
            }
        }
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
    let base_path = PathBuf::from(&home).join("lsm");
    let wal_path = base_path.join(".lsm_database.txt");
    let metadata_path = base_path.join(".lsm_metadata.txt");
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

    let metadata = FileWithPath {
        file: metadata_file,
        path: metadata_path,
    };

    let data_dir = base_path.join("data");
    fs::create_dir_all(&data_dir).expect("failed to create data directory");

    let mut db = Database::new(wal_file, metadata, data_dir);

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
