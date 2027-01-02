---
name: qwenpaw-cleanup-review
description: QwenPaw for fnOS 独立仓的审查入口，提供管理层、随包适配和事务恢复的专项依据。
whenToUse: 明确点名本技能，或独立审查 QwenPaw 且未提供 fpk-cleanup-review 时使用。工作区已有通用技能时直接使用其流程和本仓参考。
---

# QwenPaw 专项审查

按[本仓指引](../../../AGENTS.md)确认范围与授权。只审查时给出触发条件、证据位置与建议；要求优化时修改并验证。复用本轮已有状态、复现和结果。

- 查重复实现、状态归属、异步和进程时，从[模块地图](references/module-map.md)选对应行，沿原入口核对写入者、旧响应、收尾与恢复。
- 查回归、CI 或候选包时，从[验证参考](references/validation.md)选场景。普通 release、故障注入 test-hooks 与交付 musl 分开核实；保留候选包的五项前置检查。
- 涉及上游时，对照同一输入在原版、PR 与随包版本的表现。原有问题单列，提单前查重；仅明确授权时跟进内核或对外操作。

主会话实现并执行核心测试。报告实际验证范围与缺口，送审和真机记录按版本查交接。
