/// 配置系统堆分配器以限制后台工作线程产生的常驻内存碎片。
pub(crate) fn configure_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `mallopt(M_ARENA_MAX, 2)` 仅在主循环启动前设置 glibc ptmalloc 最多 2 个堆区，
    // 防止短暂存活的录屏/图像工作线程在 Linux 上长期滞留 64+ MiB 未归还堆页。
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// 主动将各堆区已释放但未归还给操作系统的空闲内存页裁剪回收。
pub(crate) fn reclaim_unused() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: glibc 的 `malloc_trim(0)` 线程安全，只将空闲 chunk 归还给内核，不影响在用对象。
    unsafe {
        libc::malloc_trim(0);
    }
}
