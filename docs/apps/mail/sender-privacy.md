# 发件人身份和远程图片

阅读菜单中的「发件人身份与图片隐私」展示原始 From、实际回复目标、身份不一致之处，以及正文能直接加载的 HTTP(S) 图片来源。来源按协议、主机和非默认端口去重。查看列表本身没有网络访问。图片地址的重定向由浏览器处理，列表展示邮件直接声明的来源。缺少 Reply-To 时回复使用 From。[RFC 5322 §3.6.2](https://datatracker.ietf.org/doc/html/rfc5322#section-3.6.2)

用户可以只给当前邮件放行图片。有可信接收端且身份检查通过时，还可将完整发件地址或精确域名加入当前收件账户的例外。域名规则不包含子域，地址规则保留本地部分的大小写。阅读菜单和账户设置均可撤销。该账户的其他窗口同步读取变化。离线 HTML 导出始终禁止外部图片。

## 接收服务需要提供的证据

收件管理员应独立提供认证服务标识、用于入站签名的 DKIM 选择器和 RSA 公钥的 base64 `p=` 值。选择器的签名域与认证服务标识相同可直接填选择器；不同时填完整的 `selector._domainkey.signing-domain`。在账户页面的「发件人身份与图片隐私」中保存。轮换密钥时更新公钥。清空这三项后保存可停用此接收端。

接收端须在边界移除冒用本端的外来认证声明，再对自行产生的 Authentication-Results、From、存在的 Reply-To、Sender、MIME-Version、Content-Type、Content-Transfer-Encoding 和完整正文使用标准 DKIM 签名。仅接收端控制此入站签名密钥。客户端用账户固定的公钥验证 RSA-SHA256 和至少 1024 位密钥，不为阅读邮件查询 DNS。收件端可依其适用规范使用更强的密钥。读取失败、签名仅覆盖部分正文、多个 From 或认证头等情况均回到逐封授权。本地导入、附件中的 EML 亦保留逐封授权。对于其他客户端已经上传到 IMAP 的邮件，服务器返回的 UID 只标识邮箱记录。此时仍需独立验证接收端签名，签名证明该版本内容的认证声明，无法追溯其进入当前文件夹的方式。此部署模式适用于能提供该签名的接收服务，尚未验证公共邮箱提供商的入站签名配置。[RFC 8601 §7.1](https://datatracker.ietf.org/doc/html/rfc8601#section-7.1) [RFC 6376 §5.4](https://datatracker.ietf.org/doc/html/rfc6376#section-5.4) [RFC 8301 §3](https://datatracker.ietf.org/doc/html/rfc8301#section-3)

确认接收端后，可展示其报告的 SPF、DKIM 和 DMARC 结果。启用长期例外还需恰有一项通过的 DMARC 结果，其报告的作者域与可见 From 域相同，且 From、显示名、回复及 Sender 地址检查没有歧义。DMARC 证明域对齐，发件邮箱的本地部分仍由该域声明。[RFC 9989 §4](https://datatracker.ietf.org/doc/html/rfc9989#section-4)

## 本地复验

先按邮件应用 README 构建 Servo 辅助程序。在仓库根运行下列命令。用例临时生成 RSA 密钥、签名邮件和回环 HTTP 计数服务器，结束后清理。Nix 邮件开发环境提供 dkimpy 和 authres，无需真实邮箱口令。

```sh
nix develop --impure --expr 'import ./bin/mail/servo-view/shell.nix' -c \
  env GDS_MAIL_SERVO_VIEW="$PWD/target/servo-view/debug/gds-mail-servo-view" \
  cargo test --locked --features mail --bin gds-mail features::privacy -- --include-ignored
```

| 实际 Servo 请求用例 | 结果 |
| --- | --- |
| A 有有效接收端签名，但尚未授权 | 0 |
| 给第一账户添加发件地址的规则，打开 B | 1，`/B.png` |
| 同名其他地址、伪造认证声明、DMARC 不同域或 fail、不同 Reply-To，逐一打开 | 新增 0 |
| 第二账户使用相同接收端公钥，或以本地文件打开已签名 A | 新增 0 |
| 撤销第一账户的地址例外，再打开 C | 新增 0 |
| 改为精确域名例外，打开 D 及同域其他邮箱 | 新增 2，`/D.png` 和 `/other.png` |

另在隔离的正式 GDS Mail 窗口通过 GreenMail IMAP 收取邮件，使用窗口输入管理员公钥。签名状态从「无已验证的接收端报告」变为接收端名称、DMARC pass 和 DKIM pass，图片仍被拦截。点击地址例外后当封 A 和之后收到的 B 分别增加一次请求。同名其他地址保留替代文本。撤销后收取 C 为零请求，另行批准域名后 C 增加一次。第二账户独立输入相同公钥，可见有效报告且例外列表为空，打开同一发件地址的邮件为零请求。单独打开已签名 A.eml 也为零请求。
