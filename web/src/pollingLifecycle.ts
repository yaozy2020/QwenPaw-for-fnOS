// 轮询生命周期由共享层承担：定时刷新、页面可见性感知、并发抑制。
// 本文件保留原有的导入路径，调用方无需改动。
export { createPollingLifecycle } from "fnos-console-ui/polling";
export type { PollingLifecycle, PollingOptions } from "fnos-console-ui/polling";
