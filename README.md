# Maggot Monitor

[服务器监控](https://status.shitpool.click) 是单独部署的 Rust / Axum 服务。宿主机指标与服务状态每 15 秒采样一次，最多保留 240 组。历史和浏览器会话保存在内存中，发布后重新积累。浏览器页面隐藏时清空展示并暂停拉取。

## 授权

在 [IAM 管理后台](https://iam.shitpool.click/admin#attributes) 选择应用 `status`，给目标主体设置布尔型属性 `status-admin` 为 `true`。输入 `false` 或 `null` 可关闭。平台管理员没有自动豁免。应用使用 OIDC 授权码、PKCE S256、nonce 和二次验证。会话最长 30 分钟，退出监控只销毁本服务会话，统一退出请前往 IAM 账号中心。

每次查看页面或调用 `GET /api/status` 时，两个独立的数据库函数分别核对 IAM 属性和身份服务会话。只接受 JSON 布尔值 true。无会话返回 401，权限不足返回 403，依赖故障返回 503。监控数据库账号只需要相应数据库的 CONNECT、函数所在 schema 的 USAGE 和两个函数的 EXECUTE。不能读取用户表。公开的 `GET /health/live` 仅返回 ok。

## 新增服务

在 [deploy/checks.json](deploy/checks.json) 数组中追加检查器，名称唯一。下例中的地址需要替换为从监控容器可达的服务。

```json
[
  {"name":"业务就绪","kind":"http","url":"https://example.com/health/ready"},
  {"name":"缓存端口","kind":"tcp","address":"cache:6379"},
  {"name":"IAM 数据库","kind":"database"}
]
```

HTTP 只接受 2xx，不跟随跳转。TCP 检查连通性。database 使用 IAM 连接执行 SELECT 1。每轮并发探测，单项限时 3 秒，最多 32 项。连续两次失败标为异常，连续两次成功恢复。检查目标只能由仓库维护者配置，勿在 URL 写凭据。新增协议可扩展 `src/metrics.rs` 的 Probe 和 measure 函数，页面会自动显示。当前网络包含 maggot-iam-ingress 和 maggot-iam_database，其他私有网络需独立接入。

## 发布与运行

推送 main 后，GitHub Actions 运行格式检查、Clippy、Rust 测试、PostgreSQL 授权回归与静态 Linux 构建。全部通过后更新 production 分支中的程序、检查器配置与源码 SHA。VPS 上的 maggot-monitor.timer 每两分钟用仓库只读部署密钥检查更新。程序与检查配置装入只读容器，健康检查失败时恢复上一版。宿主机脚本、数据库结构和密钥不随代码推送自动覆盖。

生产目录为 `/opt/maggot-monitor`。一次性初始化使用 deploy/bootstrap.sh 注册应用、属性、初始账号和数据库函数，deploy/oidc.sh 注册客户端，须在已有的 Maggot IAM 原生身份服务环境运行。日常更新不要重新初始化。部署脚本和 Compose 配置由主机管理员维护，配置变更后需同步到生产目录。容器只读挂载指定的 proc 指标文件与位于根分区的空目录，无 Docker socket，无宿主机端口。默认采集 eth0。

```sh
systemctl list-timers maggot-monitor.timer
journalctl -u maggot-monitor.service -n 30
docker exec maggot-monitor-monitor-1 /monitor --verify
```

本地验证用 `cargo test --locked` 和 `node --check web/app.js`。deploy/authorization-test.sql 只供一次性空白测试库使用。若整机、IAM 数据库或身份会话库不可用，监控页面也可能无法访问。
