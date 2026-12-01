/// 配置系统堆分配器以限制后台工作线程与大块图像缓冲产生的常驻内存碎片。
pub(crate) fn configure_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: 仅在主循环启动前设置 glibc ptmalloc 参数：
    // - `M_ARENA_MAX = 2` 防止录屏/图像工作线程长期滞留多套堆区；
    // - 固定 `M_MMAP_THRESHOLD` 与 `M_TRIM_THRESHOLD` 为 128 KiB，避免 glibc 在释放大图后把动态 mmap
    //   阈值抬升到 32 MiB，确保 >=128 KiB 的解码/渲染缓冲在释放后立即归还内核，且小堆空闲顶部及时回缩。
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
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
