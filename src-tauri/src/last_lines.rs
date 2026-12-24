use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::task::JoinHandle;

/// The end of what a process writes, which is where it says why it failed.
#[derive(Clone)]
pub struct LastLines {
    lines: Arc<Mutex<VecDeque<String>>>,
    most: usize,
}

impl LastLines {
    pub fn new(most: usize) -> Self {
        Self {
            lines: Arc::default(),
            most,
        }
    }

    /// Reads until `reader` ends. Even one whose words nobody wants is read,
    /// since a process writing into a full pipe stops.
    pub fn follow<R>(&self, reader: Option<R>) -> JoinHandle<()>
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let Self { lines, most } = self.clone();
        tokio::spawn(async move {
            let Some(reader) = reader else { return };
            let mut read = BufReader::new(reader).lines();
            while let Ok(Some(line)) = read.next_line().await {
                let mut lines = lines.lock().unwrap();
                if lines.len() >= most {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        })
    }

    pub fn text(&self) -> String {
        Vec::from(self.lines.lock().unwrap().clone()).join("\n")
    }
}
