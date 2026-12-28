# Maggot Monitor

[服务状态](https://status.shitpool.click) 允许访客直接查看服务名称、当前状态和最近 15 分钟或 1 小时的可用性。主机资源、检查地址、耗时和事件仅管理员可见。独立的 Rust / Axum 服务每 15 秒采样，最多保留 240 组，发布后重新积累。

## 管理服务

点击「管理员登录」通过 IAM 二次验证。在 [IAM 管理后台](https://iam.shitpool.click/admin#attributes) 选择应用 `status`，给目标主体设置布尔型属性 `status-admin` 为 `true`。平台管理员没有自动豁免。输入 `false` 或 `null` 可关闭权限。会话最长 30 分钟，退出监控后返回公开页。统一退出请前往 IAM 账号中心。

在「管理监控服务」中填写公开名称、类型和地址。确认删除只会停止检查和展示。名称唯一，最多 32 项。HTTP(S) 只接受 2xx，不跟随重定向。TCP 使用主机和端口，数据库检查使用现有 IAM 连接执行 SELECT 1。每轮并行探测，单项限时 3 秒。连续两次失败判为异常，连续两次成功恢复。只接受公网目标及已许可的内部服务，增加内部别名和端口需修改 `src/registry.rs` 的 trusted 并确保容器可达。请勿把凭据放进名称或地址。

## AI 与自动化

管理员在页面生成专用令牌，通过密钥管理器将其注入运行环境的 `MAGGOT_MONITOR_TOKEN`。不要在聊天或 Git 中保存令牌。工具依赖 Python 3 标准库。

```sh
python monitorctl.py list
python monitorctl.py add "示例网站" --http https://example.org/health
python monitorctl.py add "示例端口" --tcp example.org:443
python monitorctl.py delete <检查项ID>
```

令牌仅显示一次，服务端保存摘要。当前支持一个有效令牌，30 天后到期。重新生成或撤销立即使旧令牌失效。每次调用都重新验证签发者的 IAM 属性。浏览器会话和自动化令牌的用途分开。

| 路径 | 用途 | 访问条件 |
| --- | --- | --- |
| GET /api/status | 公开状态，up 数组按 names 排列，1 成功、null 失败、-1 尚未检查 | 所有人 |
| GET /api/admin | 完整监控数据 | 管理员网页会话 |
| GET /api/checks | 列出检查项和 ID | 管理员会话或 Bearer 令牌 |
| POST /api/checks | 新增，JSON 格式见 [checks.json](deploy/checks.json) | 管理员会话或 Bearer 令牌 |
| DELETE /api/checks/{id} | 删除检查项 | 管理员会话或 Bearer 令牌 |
| POST 或 DELETE /api/token | 生成或撤销令牌 | 管理员网页会话 |

浏览器写请求同时检查 Origin 和 X-Monitor-Request 头。两个数据库函数分别校验主体属性和身份会话，管理请求无法完成校验时拒绝访问。公开状态接口无需查询 IAM。仅在没有 registry.json 时从 checks.json 初始化，删除全部项目后也不会自动恢复。配置保存在宿主机 `/opt/maggot-monitor/data/registry.json`，目录由 UID 65532 持有，权限 0700，备份时需保护令牌摘要及检查地址。运行时写入先保存临时文件再原子替换。

## 发布与运行

推送 main 后，GitHub Actions 运行格式检查、Clippy、Rust 测试、PostgreSQL 授权回归与静态 Linux 构建。全部通过后更新 production 分支中的程序、初始检查器配置与源码 SHA。VPS 上的 maggot-monitor.timer 每两分钟用仓库只读部署密钥检查更新。程序在只读容器内运行，只有 /data 配置目录允许持久写入，健康检查失败时恢复上一版。宿主机脚本、数据库结构和密钥不随代码推送自动覆盖。

生产目录为 `/opt/maggot-monitor`。一次性初始化使用 deploy/bootstrap.sh 注册应用、属性、初始账号和数据库函数，deploy/oidc.sh 注册客户端，须在已有的 Maggot IAM 原生身份服务环境运行。日常更新不要重新初始化。部署脚本和 Compose 配置由主机管理员维护，配置变更后需同步到生产目录。除配置目录外，容器只读挂载指定的 proc 指标文件与位于根分区的空目录，无 Docker socket，无宿主机端口。网卡流量从只读的 `/sys/class/net/eth0/statistics` 读取，只使用 `rx_bytes` 与 `tx_bytes`。其他网卡可在宿主机服务环境中将 `MONITOR_NET_STATS` 设为对应的统计目录。

重启后，部署脚本先用本地已验证的镜像恢复容器和 HTTPS 路由，再拉取远端版本。网卡暂时缺失时，服务用空目录启动，保留其余主机指标和全部可用性检查。网卡就绪后下轮检查会重新挂载。若内核拒绝挂载，脚本只降级一次，避免反复重建。排除挂载故障后，在生产目录执行 `touch network-pending` 并启动 `maggot-monitor.service` 即可重试。下方 `--verify` 会严格检查流量计数器、主机采样、依赖与数据库授权。

```sh
systemctl list-timers maggot-monitor.timer
journalctl -u maggot-monitor.service -n 30
docker exec maggot-monitor-monitor-1 /monitor --verify
```

本地验证用 `cargo test --locked`、`node --check web/app.js` 和 `bash tests/recovery.sh`。deploy/authorization-test.sql 只供一次性空白测试库使用。IAM 故障时仍显示公开状态。整台服务器离线时本站无法访问。
