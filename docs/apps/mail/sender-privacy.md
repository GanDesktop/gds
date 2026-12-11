# 发件人身份和远程图片

阅读菜单中的「发件人身份与图片隐私」展示 From、实际回复目标、身份不一致之处，以及邮件声明的 HTTP(S) 图片来源。来源按协议、主机和非默认端口去重。查看列表本身没有网络访问。缺少 Reply-To 时回复使用 From。[RFC 5322 §3.6.2](https://datatracker.ietf.org/doc/html/rfc5322#section-3.6.2)

Blitz 原文仅解码邮件内嵌图片，打开邮件、管理规则或切换阅读模式均不会为正文下载外部图片。账户设置可查看和移除该账户已有的地址和精确域名例外。原文按离线策略呈现，命令行 `--export-html` 也始终生成离线 HTML。

## 接收服务需要提供的证据

收件管理员应独立提供认证服务标识、用于入站签名的 DKIM 选择器和 RSA 公钥的 base64 `p=` 值。选择器的签名域与认证服务标识相同可直接填选择器；不同时填完整的 `selector._domainkey.signing-domain`。在账户页面的「发件人身份与图片隐私」中保存。轮换密钥时更新公钥。清空这三项后保存可停用此接收端。

接收端须在边界移除冒用本端的外来认证声明，再对自行产生的 Authentication-Results、From、存在的 Reply-To、Sender、MIME-Version、Content-Type、Content-Transfer-Encoding 和完整正文使用标准 DKIM 签名。仅接收端控制此入站签名密钥。客户端用账户固定的公钥验证 RSA-SHA256 和至少 1024 位密钥，不为阅读邮件查询 DNS。收件端可依其适用规范使用更强的密钥。读取失败、签名仅覆盖部分正文、多个 From 或认证头等情形，以及本地导入、附件中的 EML，均不能据此给出受信结论。对于其他客户端已经上传到 IMAP 的邮件，服务器返回的 UID 只标识邮箱记录。此时仍需独立验证接收端签名，签名证明该版本内容的认证声明，无法追溯其进入当前文件夹的方式。此部署模式适用于能提供该签名的接收服务，尚未验证公共邮箱提供商的入站签名配置。[RFC 8601 §7.1](https://datatracker.ietf.org/doc/html/rfc8601#section-7.1) [RFC 6376 §5.4](https://datatracker.ietf.org/doc/html/rfc6376#section-5.4) [RFC 8301 §3](https://datatracker.ietf.org/doc/html/rfc8301#section-3)

确认接收端后，可展示其报告的 SPF、DKIM 和 DMARC 结果。判断接收端报告和发件人是否对齐，还需恰有一项通过的 DMARC 结果，其报告的作者域与可见 From 域相同，且 From、显示名、回复及 Sender 地址检查没有歧义。DMARC 证明域对齐，发件邮箱的本地部分仍由该域声明。[RFC 9989 §4](https://datatracker.ietf.org/doc/html/rfc9989#section-4)

## 本地复验

在仓库根目录运行以下命令。账户规则测试覆盖身份有歧义、回复地址不一致、规则的精确匹配与撤销，以及两个账户的隔离。正文准备测试覆盖离线文档的清洗和 CID 图片解析。需检查实际网络时，用回环跟踪夹具生成样本，再从桌面打开两封信并查看请求日志。[阅读窗复验](reader-verification.md#内嵌图片与外部资源)

```sh
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --features mail --bin gds-mail features::privacy
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --features mail --bin gds-mail features::render::presentation
```
