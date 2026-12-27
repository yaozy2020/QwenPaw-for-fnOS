# QwenPaw for fnOS 取证请求（只读）

适用外壳版本：1.7.x – 1.8.x。目的：定位“内核已安装成功，但启动健康检查失败”的具体失败类型，同时判定是否由“文件被删除 / 被还原”或“权限 / ACL”引起。

## 请先读这三条

1. **全程只读**：脚本不写配置、不重启服务、不停止应用、不卸载、不修改任何数据库。
2. **不要读取或发送 token 内容**：`supervisor-token`、`fnos-init-token` 只列权限与属主，不打印内容。若输出里意外出现 token，请先删掉再发。
3. **取证期间不要在应用中心点“启动 / 停止 / 卸载 / 清除数据”**，也不要重启 NAS。先把现场取下来，再做任何操作。

## 怎么执行

用 root 身份执行（先 `sudo -i`，或 `sudo bash`），把下面**整段**一次性粘贴回车。跑完会打印并保存到 `/tmp/qwenpaw-evidence-<时间>.txt`。

```bash
OUT="/tmp/qwenpaw-evidence-$(date +%Y%m%d-%H%M%S).txt"
{
echo "=== QwenPaw for fnOS 只读取证 ==="

echo
echo "### 1. 时间与环境"
date; date -u; uname -a; id
head -5 /etc/os-release 2>/dev/null

echo
echo "### 2. 安装根与目录"
for d in /var/apps/qwenpaw /vol*/@appcenter/qwenpaw /vol*/@appdata/qwenpaw; do
  [ -e "$d" ] || continue
  echo "-- $d"
  ls -ld "$d"
  ls "$d" 2>/dev/null | head -30
done

echo
echo "### 3. 自动定位 VAR / VENV / TARGET"
VAR=""
for d in /var/apps/qwenpaw/var /vol*/@appdata/qwenpaw /vol*/@appcenter/qwenpaw/var; do
  [ -f "$d/supervisor.log" ] && { VAR="$d"; break; }
done
[ -n "$VAR" ] || VAR="/var/apps/qwenpaw/var"
VENV=""
for d in /var/apps/qwenpaw/home/venv /vol*/@apphome/qwenpaw/venv /vol*/@appdata/qwenpaw/home/venv /vol*/@appcenter/qwenpaw/home/venv; do
  [ -d "$d" ] && { VENV="$d"; break; }
done
TARGET=""
for d in /var/apps/qwenpaw/target /vol*/@appcenter/qwenpaw; do
  [ -d "$d" ] && { TARGET="$d"; break; }
done
echo "VAR=$VAR"
echo "VENV=$VENV"
echo "TARGET=$TARGET"

echo
echo "### 4. var 目录清单（仅元数据，不读取任何 token 内容）"
ls -l "$VAR" 2>/dev/null | head -60

echo
echo "### 5. 健康检查诊断（最关键）"
for f in supervisor.log qwenpaw-config.log qwenpaw-callback-trace.log; do
  p="$VAR/$f"
  [ -f "$p" ] || continue
  echo "-- $p"
  stat -c '大小 %s 字节，修改时间 %y' "$p"
  grep -n "health_timeout\|健康检查\|最后失败\|检查地址\|spawn_failed\|版本不一致\|版本钉\|仅安装外壳\|启动失败" "$p" | tail -40
done
echo "-- supervisor.log 末尾 80 行"
tail -80 "$VAR/supervisor.log" 2>/dev/null
echo "-- qwenpaw.log 末尾 60 行"
tail -60 "$VAR/qwenpaw.log" 2>/dev/null

echo
echo "### 6. 端口与监听"
for f in kernel_port_actual service_port service_port_mode supervisor-port; do
  printf '%s = ' "$f"
  if [ -f "$VAR/$f" ]; then cat "$VAR/$f"; else echo "(缺失)"; fi
done
echo "-- kernel.pid"
cat "$VAR/kernel.pid" 2>/dev/null || echo "(缺失)"
echo "-- 监听端口"
P1=""
if [ -f "$VAR/kernel_port_actual" ]; then P1=$(tr -dc '0-9' < "$VAR/kernel_port_actual"); fi
[ -n "$P1" ] || P1=44221
if command -v ss >/dev/null 2>&1; then
  ss -ltnp 2>/dev/null | head -80
  echo "-- 候选内核端口 ${P1} / 44221 的监听行"
  ss -ltnp 2>/dev/null | grep -E ":(${P1}|44221)[[:space:]]" || echo "(未监听)"
else
  echo "(无 ss)"
fi
echo "-- qwenpaw 相关进程（不含僵尸）"
ps -eo pid,ppid,user,etime,args 2>/dev/null | grep -i qwenpaw | grep -v grep | grep -v defunct | head -20
echo "-- qwenpaw 僵尸进程数量"
ps -eo stat,args 2>/dev/null | grep -i qwenpaw | grep -c defunct

echo
echo "### 7. 版本钉 / 补丁标记 / 内核版本"
echo "-- 已安装外壳版本"
for m in "$TARGET/manifest" /var/apps/qwenpaw/target/manifest /vol*/@appcenter/qwenpaw/manifest; do
  [ -f "$m" ] || continue
  echo "($m)"
  grep -E '^(appname|version|os_min_version)' "$m"
done
echo "-- 版本钉 ($VAR/qwenpaw-version)"
cat "$VAR/qwenpaw-version" 2>/dev/null || echo "(无版本钉)"
echo "-- base-path 补丁标记"
if [ -e "$VENV/.qwenpaw-base-path-patch" ]; then
  ls -l "$VENV/.qwenpaw-base-path-patch"
else
  echo "(无标记 → 健康检查探测 /api/version)"
fi
echo "-- 随包补丁目录"
ls -d "$TARGET"/www/patches/* 2>/dev/null || echo "(未找到)"
echo "-- venv 内 qwenpaw 相关包目录"
ls -d "$VENV"/lib/python3.*/site-packages/qwenpaw* 2>/dev/null || echo "(未找到)"
echo "-- venv 元数据版本（只读探测，不启动内核）"
if [ -n "$VENV" ] && [ -x "$VENV/bin/python3" ]; then
  "$VENV/bin/python3" -c "import importlib.metadata as m; print(m.version('qwenpaw'))" 2>&1 | tail -3
else
  echo "(无 venv python)"
fi

echo
echo "### 8. 直连内核 /api/version（候选端口 × 两条路径）"
PORTS=""
for f in kernel_port_actual service_port; do
  if [ -f "$VAR/$f" ]; then
    p=$(tr -dc '0-9' < "$VAR/$f")
    [ -n "$p" ] && PORTS="$PORTS $p"
  fi
done
PORTS="$PORTS 44221"
for port in $PORTS; do
  for path in /api/version /app/qwenpaw/web/api/version; do
    printf 'port=%s path=%s -> ' "$port" "$path"
    if command -v curl >/dev/null 2>&1; then
      curl -sS -m 3 -w '\n[HTTP %{http_code}]\n' "http://127.0.0.1:$port$path" 2>&1 | head -c 400
      echo
    else
      echo "(无 curl)"
    fi
  done
done

echo
echo "### 9. 关键文件属主与权限（token 文件只看元数据）"
for p in "$VAR/qwenpaw-version" "$VAR/kernel_port_actual" "$VAR/service_port" \
         "$VAR/service_port_mode" "$VAR/supervisor-port" "$VAR/kernel.pid" \
         "$VAR/supervisor-token" "$VAR/fnos-init-token" "$VENV/.qwenpaw-base-path-patch"; do
  if [ -e "$p" ]; then stat -c '%A %U:%G %s %n' "$p"; else echo "(缺失) $p"; fi
done

echo
echo "### 10. Socket 与内核进程环境（只列变量名与数量）"
for s in "$TARGET/app.sock" /var/apps/qwenpaw/app.sock /vol*/@appcenter/qwenpaw/app.sock \
         /vol*/@appdata/qwenpaw/supervisor-control.sock /var/apps/qwenpaw/supervisor-control.sock; do
  [ -e "$s" ] && stat -c '%A %U:%G %s %n' "$s"
done
KP=""
if [ -f "$VAR/kernel.pid" ]; then KP=$(tr -dc '0-9' < "$VAR/kernel.pid"); fi
if [ -n "$KP" ] && [ -r "/proc/$KP/environ" ]; then
  echo "内核 PID=$KP"
  echo "TRIM_* 变量数: $(tr '\0' '\n' < "/proc/$KP/environ" | grep -c '^TRIM_')"
  echo "wizard_* 变量数: $(tr '\0' '\n' < "/proc/$KP/environ" | grep -c '^wizard_')"
  echo "QWENPAW_* 变量名: $(tr '\0' '\n' < "/proc/$KP/environ" | grep '^QWENPAW_' | cut -d= -f1 | tr '\n' ' ')"
  echo
else
  echo "(未找到运行中的内核进程环境)"
fi

echo
echo "### 11. doctor --json（只读）"
SUP=""
for b in "$TARGET/bin/qwenpaw-supervisor" /var/apps/qwenpaw/cmd/qwenpaw-supervisor /vol*/@appcenter/qwenpaw/bin/qwenpaw-supervisor; do
  [ -x "$b" ] && { SUP="$b"; break; }
done
echo "SUP=$SUP"
if [ -n "$SUP" ]; then "$SUP" doctor --json 2>&1 | head -80; fi

echo
echo "### 12. journal 摘要"
if command -v journalctl >/dev/null 2>&1; then
  echo "-- 最近 3 小时 qwenpaw / 应用中心相关（末尾 150 行）"
  journalctl --since "-3h" --no-pager 2>/dev/null | grep -iE "qwenpaw|trim_app" | tail -150
  echo "-- 最近 24 小时 invalid platform identity 出现次数"
  journalctl --since "-24h" --no-pager 2>/dev/null | grep -c "invalid platform identity"
else
  echo "(无 journalctl)"
fi

echo
echo "### 13. 磁盘与内存"
df -h / /vol* 2>/dev/null | head -20
free -m 2>/dev/null | head -5

echo
echo "### 14. 路径权限与 ACL（判定“权限/ACL 导致读不到文件”）"
for p in "$VAR" "$VAR/qwenpaw-version" "$VAR/kernel_port_actual" "$VENV" "$VENV/.qwenpaw-base-path-patch"; do
  [ -e "$p" ] || { echo "(缺失) $p"; continue; }
  echo "-- $p"
  if command -v namei >/dev/null 2>&1; then namei -l "$p"; else ls -ld "$p"; fi
done
echo "-- ACL (getfacl)"
if command -v getfacl >/dev/null 2>&1; then
  for p in "$VAR" "$VENV" "$VENV/.qwenpaw-base-path-patch" "$VAR/qwenpaw-version"; do
    [ -e "$p" ] || continue
    getfacl -p "$p" 2>/dev/null
  done
else
  echo "(无 getfacl)"
fi

echo
echo "### 15. 监督者与内核的运行身份（对照文件属主）"
SP=""
if [ -f "$VAR/supervisor.pid" ]; then SP=$(tr -dc '0-9' < "$VAR/supervisor.pid"); fi
for pid in "$SP" "$KP"; do
  [ -n "$pid" ] || continue
  if [ -r "/proc/$pid/status" ]; then
    echo "-- PID $pid"
    grep -E '^(Name|Uid|Gid|PPid|State)' "/proc/$pid/status"
    echo "exe: $(readlink -f "/proc/$pid/exe" 2>/dev/null)"
    echo "cwd: $(readlink -f "/proc/$pid/cwd" 2>/dev/null)"
  else
    echo "(进程 $pid 不在)"
  fi
done

echo
echo "### 16. 补丁标记与入口文件摘要（判定“文件被删 / 被还原”）"
echo "-- base-path 标记内容（补丁清单指纹，非敏感）"
if [ -f "$VENV/.qwenpaw-base-path-patch" ]; then
  cat "$VENV/.qwenpaw-base-path-patch"
else
  echo "(无标记)"
fi
echo "-- venv 内入口三文件摘要"
for f in fnos_entry.py auth.py _app.py; do
  p=$(ls "$VENV"/lib/python3.*/site-packages/qwenpaw/app/"$f" 2>/dev/null | head -1)
  if [ -n "$p" ]; then sha256sum "$p"; else echo "(缺失) $f"; fi
done
echo "-- qwenpaw dist-info 目录（多个即混合残留）"
ls -d "$VENV"/lib/python3.*/site-packages/qwenpaw-*.dist-info 2>/dev/null || echo "(未找到)"
echo "-- 随包载荷摘要（用于比对）"
for f in fnos_entry.py auth.py _app.py; do
  for d in "$TARGET"/www/patches/*/payload/app; do
    [ -f "$d/$f" ] && sha256sum "$d/$f"
  done
done

echo
echo "### 17. 事件时间线（判定“谁在内核就绪后立刻停了它”）"
echo "-- supervisor.log 中停止 / 回滚 / 取消 / 信号相关行"
grep -n "SIGTERM\|停止\|回滚\|取消\|rollback\|shutdown\|恢复\|recovery\|健康检查\|spawn" "$VAR/supervisor.log" 2>/dev/null | tail -60
echo "-- qwenpaw-config.log 末尾 60 行（安装 / 升级回调）"
tail -60 "$VAR/qwenpaw-config.log" 2>/dev/null
echo "-- 安装 pip 日志末尾 60 行"
tail -60 "$VAR/qwenpaw-upgrade.log.pip" 2>/dev/null
echo "-- journal 最近 6 小时 qwenpaw / 监督者 / 应用中心相关（末尾 300 行）"
if command -v journalctl >/dev/null 2>&1; then
  journalctl --since "-6h" --no-pager 2>/dev/null | grep -iE "qwenpaw|supervisor|trim_app|appcenter" | tail -300
else
  echo "(无 journalctl)"
fi

echo
echo "### 18. Gateway 拒绝原因统计（判定安装 403 属于哪一条）"
if command -v journalctl >/dev/null 2>&1; then
  echo "-- 按原因计数（最近 24 小时）"
  journalctl --since "-24h" --no-pager 2>/dev/null | grep "\[Gateway\] forbidden" | sed 's/.*forbidden: //' | sort | uniq -c | sort -rn
  echo "-- 最近 30 条（带时间戳）"
  journalctl --since "-24h" --no-pager 2>/dev/null | grep "\[Gateway\] forbidden" | tail -30
fi
echo "-- supervisor.log 中的 forbidden 行"
grep -n "forbidden" "$VAR/supervisor.log" 2>/dev/null | tail -30

echo
echo "### 19. 事务与状态文件内容（均非 token）"
for f in install.pid shutdown-generation.json settings-transaction.json qwenpaw-version \
         service_port service_port_mode kernel_port_actual supervisor-port qwenpaw-log-level \
         web_proxy_port web_proxy_public; do
  p="$VAR/$f"
  if [ -f "$p" ]; then
    echo "== $f ($(stat -c '%A %U:%G %s 字节 %y' "$p"))"
    head -c 400 "$p"; echo
  else
    echo "(缺失) $f"
  fi
done
echo "-- 入口迁移记录（仅元数据）"
stat -c '%A %U:%G %s %n' "$VAR/entry-login-default.v1" 2>/dev/null || echo "(无入口迁移记录)"

echo
echo "### 20. token 文件形状与监督者实例（不打印任何 token 内容）"
for f in supervisor-token fnos-init-token; do
  p="$VAR/$f"
  if [ -f "$p" ]; then
    echo "== $f"
    stat -c '%A %U:%G %s 字节 %y' "$p"
    echo "去换行后字符数: $(tr -d '\n' < "$p" | wc -c)"
    echo "非十六进制字符数: $(tr -d '\n' < "$p" | LC_ALL=C grep -c '[^0-9a-fA-F]' || true)"
    echo "非 ASCII 字节数: $(LC_ALL=C tr -d '\000-\177' < "$p" | wc -c)"
  else
    echo "(缺失) $f"
  fi
done
echo "-- 记录的监督者身份"
cat "$VAR/supervisor.pid" 2>/dev/null || echo "(无 supervisor.pid)"
cat "$VAR/supervisor.pid.starttime" 2>/dev/null || echo "(无 supervisor.pid.starttime)"
echo "-- 实际在跑的监督者进程"
if command -v pgrep >/dev/null 2>&1; then
  for pid in $(pgrep -f qwenpaw-supervisor 2>/dev/null); do
    echo "pid=$pid starttime=$(awk '{print $22}' "/proc/$pid/stat" 2>/dev/null) exe=$(readlink -f "/proc/$pid/exe" 2>/dev/null)"
  done
else
  echo "(无 pgrep)"
fi

echo
echo "### 21. 存储与磁盘健康（只读；不要卸载、不要跑 fsck）"
echo "-- 块设备与挂载"
lsblk -o NAME,MODEL,SERIAL,SIZE,TRAN,ROTA,MOUNTPOINT 2>/dev/null || echo "(无 lsblk)"
findmnt -no SOURCE,TARGET,FSTYPE,OPTIONS 2>/dev/null | head -30
echo "-- 数据卷是否变成只读（fnOS 的 /bin、/usr、/etc 等系统目录本来就是只读，不算异常）"
awk '$4 ~ /(^|,)ro(,|$)/ && $2 ~ /^\/(vol|var\/apps|home|shares)/ {print $2, $3, $4}' /proc/mounts
echo "(以上若无输出，表示数据卷均为可写)"
echo "-- 设备型号与容量"
for b in /sys/block/sd* /sys/block/nvme*; do
  [ -e "$b" ] || continue
  n=$(basename "$b")
  echo "$n: model=$(cat "$b/device/model" 2>/dev/null) 扇区数=$(cat "$b/size" 2>/dev/null) removable=$(cat "$b/removable" 2>/dev/null)"
done
echo "-- 内核日志中的磁盘 / IO 错误（最近 200 行）"
dmesg -T 2>/dev/null | grep -iE "I/O error|ata[0-9]|nvme|reset|timeout|EXT4-fs error|remount|bad sector|CRC|link down" | tail -200
echo "-- journal 内核消息（最近 7 天）"
if command -v journalctl >/dev/null 2>&1; then
  journalctl -k --since "-7d" --no-pager 2>/dev/null | grep -iE "I/O error|ata[0-9]|nvme|reset|timeout|EXT4-fs|remount|read-only|bad sector" | tail -200
fi
echo "-- SMART（只读；未安装则跳过）"
if command -v smartctl >/dev/null 2>&1; then
  for d in /dev/sd? /dev/nvme?n?; do
    [ -b "$d" ] || continue
    echo "== $d"
    smartctl -a "$d" 2>&1 | head -60
  done
else
  echo "(无 smartctl)"
fi

echo
echo "### 取证结束"
} 2>&1 | tee "$OUT"
echo
echo "已保存到：$OUT"
```

## 回传方式

- 把 `/tmp/qwenpaw-evidence-<时间>.txt` 的**全文文本**贴回或作为附件发回，截图不能代替文本。
- 某条命令报错也没关系，把报错原样一起发回。
- 如果应用当前是停止状态、或者某些段落显示“(缺失)”，属于正常现象，照发即可。

## 补充命令：重试安装时同步抓取内核响应（只读，强烈建议）

安装失败会立刻回滚，现场证据随之消失。在**点下安装之后**立刻运行下面这段，它每秒记录一次内核端口、两条路径的 HTTP 状态、补丁标记是否存在，输出到 `/tmp/qwenpaw-probe.log`。跑满 2 分钟后把该文件发回。

```bash
VENV=""
for d in /var/apps/qwenpaw/home/venv /vol*/@apphome/qwenpaw/venv /vol*/@appdata/qwenpaw/home/venv; do
  [ -d "$d" ] && { VENV="$d"; break; }
done
VAR=/var/apps/qwenpaw/var
for i in $(seq 1 120); do
  P=""
  for f in kernel_port_actual service_port; do
    [ -f "$VAR/$f" ] && { p=$(tr -dc '0-9' < "$VAR/$f"); [ -n "$p" ] && P="$p" && break; }
  done
  printf '%s port=%s ' "$(date +%T)" "${P:-none}"
  if [ -n "$P" ]; then
    for path in /api/version /app/qwenpaw/web/api/version; do
      printf '%s=%s ' "$path" "$(curl -s -m 1 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$P$path" 2>/dev/null)"
    done
  fi
  if [ -n "$VENV" ] && [ -e "$VENV/.qwenpaw-base-path-patch" ]; then printf 'marker=yes '; else printf 'marker=no '; fi
  if [ -n "$VENV" ]; then
    printf 'distinfo=%s' "$(ls -d "$VENV"/lib/python3.*/site-packages/qwenpaw-*.dist-info 2>/dev/null | wc -l)"
  fi
  echo
  sleep 1
done | tee /tmp/qwenpaw-probe.log
```

## 补充命令：失败时间窗的完整 journal（最关键）

主脚本的 journal 摘要有截断，会丢掉失败那一刻的平台事件。请把下面的时间换成**实际失败时间前后 3 分钟**再跑一次，把输出原文发回（本次已知一次失败在 `2026-12-26 15:06`）：

```bash
journalctl --since "2026-12-26 15:05" --until "2026-12-26 15:08" --no-pager
```

如果不确定时间，可先看平台事件：

```bash
journalctl --since "-24h" --no-pager | grep -E "APP_STOPPED|APP_STARTED|TRIMEVENT" | tail -40
```

## 请另外提供这几项（文字或截图）

1. **访问方式**：这次是用飞牛桌面入口、独立 Web 反代地址、手机浏览器直连，还是外层反向代理（nginx / caddy 等）域名打开控制台的？如果有外层反代，请说明它是否原样转发 `Host`，以及是否设置了 `X-Forwarded-Host` 和 `X-Forwarded-Proto`。（这一条决定 403 属于哪一层）
2. **概览页截图**：是否显示“需要恢复 / Recovery Needed”、当前内核版本、端口、运行状态。
3. **部署版本卡截图**：当前版本钉、已选下载源，以及安装进度或错误提示全文。
4. **点“安装 / 升级”时的完整提示原文**（例如“安装未开始：Forbidden”）。
5. **失败发生的大致时间**（精确到分钟即可，例如 `2026-12-26 15:06`）。如果知道，请再补跑一条该时间前后 3 分钟的完整 journal：
   `journalctl --since "2026-12-26 15:05" --until "2026-12-26 15:08" --no-pager`
6. **是否有人或工具改过 `var` 目录下的文件**（尤其是 `supervisor-token`、`fnos-init-token`、`qwenpaw-version`、`kernel_port_actual`），以及是否用 root 手动执行过删除 / 覆盖 / 改权限。
7. **改用飞牛桌面入口重试一次安装**，并把这次的控制台完整错误文本发回（安装失败时面板会显示包含「检查地址 / 已尝试轮次 / 耗时 / 最后失败」的诊断）。
8. **重试时请顺手记录时间**，用于再取一次时间窗 journal。

## 附：日志里“最后失败”各类含义（供对照，不必自行下结论）

| 日志中的“最后失败” | 含义 |
|---|---|
| `连接内核失败` | 健康检查探测的端口与内核实际监听端口不一致 |
| `内核返回 HTTP 404`（或其他非 200） | 探测路径与 base-path 补丁状态不一致（有标记时探测 `/app/qwenpaw/web/api/version`，无标记时探测 `/api/version`） |
| `内核版本不一致：期望 X，实际 Y` | venv 元数据版本与运行中内核返回的版本不一致，常见于多次安装/卸载后 venv 残留 |
| `版本响应缺少字符串字段 version` / `JSON 无效` | 内核在该路径返回的不是预期的版本接口内容 |
| `健康检查已取消` / `已超过截止时间` | 检查在期限内未完成，被取消或超时 |

## 为什么取这些

- 健康检查是管理程序直连 `http://127.0.0.1:{端口}{base_path}/api/version`，要求 HTTP 200 且 `version` 与期望一致；它不经过飞牛网关，也不涉及平台身份。
- 因此 `invalid platform identity` 只能说明“有请求未带平台身份头访问了应用入口”，无法解释健康检查失败；第 12 段只用于确认它与失败时间是否相关。
- 第 5 段的诊断行会直接写出「检查地址 / 已尝试轮次 / 耗时 / 最后失败」，配合第 6、7、8 段的端口、版本钉、补丁标记与两条路径的实际响应，即可判定属于上表哪一类。
- 第 7、8、10、14、15、16 段同时用于判定另外两类怀疑：
  - **文件被删除或被还原**：标记 `.qwenpaw-base-path-patch` 还在、但 venv 内补丁文件被还原/删除时，内核按根路径提供服务而健康检查仍探测 `/app/qwenpaw/web/api/version`，会稳定返回 404；版本钉 `qwenpaw-version` 丢失会直接对应日志里的“首次安装未提供合法版本钉”；`dist-info` 出现多个或缺失会对应“版本不一致”。
  - **权限 / ACL**：健康检查的 TCP 连接本身不受 ACL 影响，受影响的是“读文件”环节——标记读不到会被静默当作“未打补丁”而改探根路径；venv 元数据读不到会报“无法读取内核版本元数据或读取超时”；`kernel_port_actual` 读不到会回退到偏好端口。第 14、15 段用于确认运行身份与文件属主、ACL 是否一致。
  - **存储层（转接卡 / 盘本身）**：第 21 段若出现 `I/O error`、链路 `reset`、`timeout`、`EXT4-fs error`、挂载变成只读或 SMART 异常，说明底层写入不可靠。这能解释“`supervisor-token` 内容被写坏”“venv 留下半成品 / 混合版本”“平台侧应用记录异常”，此时应先解决存储问题并备份，不要在不稳定盘上反复重装。
