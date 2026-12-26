use tokio::runtime::{Builder, Runtime};

const THREADS: usize = 1;

pub struct FetchRuntime(Option<Runtime>);

impl FetchRuntime {
    pub fn new() -> Self {
        let runtime = Builder::new_multi_thread()
            .worker_threads(THREADS)
            .thread_name("fetch")
            .enable_all()
            .build()
            .expect("the system can start one thread");
        FetchRuntime(Some(runtime))
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.0
            .as_ref()
            .expect("the runtime lives until drop")
            .block_on(future)
    }
}

impl Drop for FetchRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}
