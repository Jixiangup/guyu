use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::episodes::Request;

#[derive(Clone, Deserialize, Serialize)]
pub struct Job {
    pub request: Request,
    pub link: Option<String>,
    pub due: u64,
    pub revision: i64,
    #[serde(default)]
    pub last_report: Option<String>,
}

pub struct Queue {
    path: PathBuf,
    jobs: Mutex<Vec<Job>>,
    pub changed: Notify,
    pub submission: tokio::sync::Mutex<()>,
}

impl Queue {
    pub fn open(path: PathBuf) -> Result<Self> {
        let jobs = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("无法读取任务记录")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error).context("无法打开任务记录"),
        };
        Ok(Self {
            path,
            jobs: Mutex::new(jobs),
            changed: Notify::new(),
            submission: tokio::sync::Mutex::default(),
        })
    }

    pub fn submit(&self, request: Request, link: Option<String>, revision: i64) -> Result<()> {
        self.change(|jobs| {
            if let Some(job) = jobs.iter_mut().find(|job| job.request == request) {
                if job.revision == revision {
                    return;
                }
                job.revision = revision;
                job.due = now();
                job.last_report = None;
                if link.is_some() {
                    job.link = link;
                }
            } else {
                jobs.push(Job {
                    request,
                    link,
                    due: now(),
                    revision,
                    last_report: None,
                });
            }
        })?;
        self.changed.notify_one();
        Ok(())
    }

    pub fn next(&self) -> Result<Option<Job>> {
        let jobs = self.jobs.lock().map_err(|_| anyhow!("任务队列无法读取"))?;
        Ok(jobs
            .iter()
            .min_by_key(|job| (job.due, job.revision))
            .cloned())
    }

    pub fn backlog(&self, active: Option<(&Request, i64)>) -> Result<(usize, usize)> {
        let jobs = self.jobs.lock().map_err(|_| anyhow!("任务队列无法读取"))?;
        let current_time = now();
        let waiting = jobs
            .iter()
            .filter(|job| active != Some((&job.request, job.revision)));
        let mut ready = 0;
        let mut scheduled = 0;
        for job in waiting {
            if job.due <= current_time {
                ready += 1;
            } else {
                scheduled += 1;
            }
        }
        Ok((ready, scheduled))
    }

    pub fn finish(
        &self,
        completed: &Job,
        next_due: Option<u64>,
        report: Option<String>,
    ) -> Result<()> {
        self.change(|jobs| {
            if let Some(index) = jobs.iter().position(|job| {
                job.request == completed.request && job.revision == completed.revision
            }) {
                if let Some(due) = next_due {
                    jobs[index].due = due;
                    jobs[index].last_report = report;
                } else {
                    jobs.remove(index);
                }
            }
        })
    }

    pub fn unfollow(&self, request: &Request) -> Result<()> {
        self.change(|jobs| jobs.retain(|job| &job.request != request))?;
        self.changed.notify_one();
        Ok(())
    }

    fn change(&self, edit: impl FnOnce(&mut Vec<Job>)) -> Result<()> {
        let mut jobs = self.jobs.lock().map_err(|_| anyhow!("任务队列无法写入"))?;
        let mut updated = jobs.clone();
        edit(&mut updated);
        let parent = self.path.parent().context("缺少任务记录目录")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(file.as_file_mut(), &updated)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).context("无法保存任务记录")?;
        *jobs = updated;
        Ok(())
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_preserves_subscriptions_and_old_job_cannot_remove_new_request() -> Result<()> {
        let tree = tempfile::tempdir()?;
        let path = tree.path().join("jobs.json");
        let queue = Queue::open(path.clone())?;
        let request = Request::parse("凡人修仙传")?.0;
        queue.submit(request.clone(), None, 1)?;
        let old = queue.next()?.context("missing job")?;
        queue.submit(
            request,
            Some("https://pan.quark.cn/s/example".to_owned()),
            2,
        )?;
        queue.finish(&old, None, None)?;
        let new = Queue::open(path)?.next()?.context("lost job")?;
        assert_eq!(new.revision, 2);
        assert!(new.link.is_some());
        Ok(())
    }
}
