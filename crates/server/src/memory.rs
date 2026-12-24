//! 让 glibc 把用完的内存还给系统。

/// 主程序启动时调用，此时还没有其他线程。
pub fn setup() {
    // SAFETY: 只调整分配器的参数
    #[cfg(target_env = "gnu")]
    unsafe {
        // 大块内存（主要是图片）用完立即归还，否则查重后会多占几十 MB
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        // 默认每个线程各留一份空闲内存
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// 归还已经释放、但还留在手里的内存
pub fn trim() {
    // SAFETY: 不影响正在使用的内存
    #[cfg(target_env = "gnu")]
    unsafe { libc::malloc_trim(0) };
}
