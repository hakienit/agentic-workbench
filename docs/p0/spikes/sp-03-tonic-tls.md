# SP-03: TLS của `tonic` 0.14: client auth tuỳ chọn, chứng chỉ peer theo request, giới hạn message

Ngày chạy: 2026-12-14. Mã: `spikes/sp-03-tonic-tls/` (spike bỏ đi, không phải mã sản phẩm; cách chạy trong `README.md` của nó). Câu hỏi và tiêu chí: `docs/p0/10-implementation-plan-acceptance-tests.md` §4 SP-03.

## Kết luận

| # | Câu hỏi | Kết quả |
|---|---|---|
| 1 | Một server `tonic` 0.14 trên một cổng nhận cả client có và không có chứng chỉ; handler đọc chứng chỉ peer | **PASS** |
| 2 | Tầng ứng dụng từ chối mọi RPC trừ `Enroll` khi không có chứng chỉ, bằng allowlist sinh từ descriptor | **PASS** |
| 3 | Bidi stream sống qua keepalive và idle dài | **PASS** (kèm giới hạn đã nêu ở dưới) |
| 4 | Giới hạn encode và decode đặt tường minh; mặc định; mã lỗi | **PASS** về khả năng; **mã lỗi khác tài liệu** (`OUT_OF_RANGE`, không phải `RESOURCE_EXHAUSTED`) |
| 5 | Verifier chuẩn của `rustls`: chuỗi, hostname, EKU | **PASS** |

SP-03 đạt theo tiêu chí "Đạt" của mục 10 §4: không dùng phương án lùi của ADR-0014 (không cần listener thứ ba, mục 01 §5.3 và compose không đổi). Tổng: 50 check `[PASS]`, 0 `[FAIL]`, một lần chạy đầy đủ khoảng 40 s. Log đầy đủ của lần chạy cuối: `spikes/sp-03-tonic-tls/last-run.txt`. Các khối "Quan sát" dưới đây là trích từ log đó, có rút gọn (chỗ rút gọn ghi `...`); dòng nào không rút gọn là nguyên văn.

Chưa làm hoặc chưa kiểm:
- Chạy trên macOS arm64 (Darwin), không phải Linux như mục 10 §4 ghi. Các kiểm tra ở đây đều nằm trong `rustls`/`tonic`/`hyper`, không gọi API riêng của hệ điều hành, nhưng chưa chạy trên Linux. Chạy lại `cargo run --release` trên Linux trước khi đóng M0.
- Idle 35 s với keepalive 10 s/5 s, không phải idle 10 phút với keepalive 60 s trở lên của ADR-0002 điểm 4. Giá trị sản phẩm chưa được thử.
- Không có proxy, nginx, Cloudflare hay edge nào giữa hai bên; chỉ có một bộ chuyển TCP viết tay trên loopback. Hành vi của edge (research §2) vẫn chưa kiểm.
- Không thử CRL, OCSP, chuỗi có CA trung gian, TLS 1.2 (tonic/rustls chọn TLS 1.3 giữa hai đầu này).
- Client trong spike giữ nguyên PEM của CA làm root. Lúc enroll thật, daemon chỉ có SHA-256 của CA trong token (01 §7 điểm 4) và phải lấy chuỗi chứng chỉ từ server rồi so dấu vân tay; bước khởi tạo lòng tin đó không được thử ở đây. Kết luận câu 5 không đổi (verifier chuẩn với root cho trước), nhưng cách nạp root từ fingerprint cần được viết và kiểm ở task enroll.
- Handler `Connect` trong spike dừng ngay khi `Streaming::message()` trả lỗi; chưa thử việc handler đọc tiếp sau lỗi decode.
- Không đo hiệu năng.

## Phiên bản (từ `Cargo.lock`)

`tonic` 0.14.10 (features `tls-ring`; không bật `tls-native-roots` hay `tls-webpki-roots`), `tonic-prost` 0.14.10, `tonic-prost-build` 0.14.10, `prost` 0.14.6, `protox` 0.10.0 (biên dịch proto không cần `protoc`; máy này không có `protoc` và `buf`), `rustls` 0.23.49, `tokio-rustls` 0.26.6, `rustls-webpki` 0.103.17, `hyper` 1.13.1, `h2` 0.4.21, `tokio` 1.54.2, `rcgen` 0.14.12 (tạo chứng chỉ test), `x509-parser` 0.18.1, `ring` 0.17.14. `cargo tree` không có `openssl` hay `native-tls`. `rustc`/`cargo` 1.99.0. Phiên bản lấy từ `cargo search` rồi đối chiếu `Cargo.lock`.

## Câu 1: một cổng, client auth tuỳ chọn, đọc chứng chỉ peer: PASS

API:
- Server: `ServerTlsConfig::new().identity(..).client_ca_root(ca).client_auth_optional(true)`. Bên trong, `tonic` dùng `WebPkiClientVerifier::builder(roots).allow_unauthenticated()` (`tonic-0.14.10/src/transport/server/service/tls.rs`). `client_auth_optional` chỉ có tác dụng khi đã gọi `client_ca_root`.
- Handler: `tonic::Request::peer_certs() -> Option<Arc<Vec<CertificateDer<'static>>>>` (tính năng `tls-connect-info` do `tls-ring` bật). `None` khi client không gửi chứng chỉ.
- Tầng tower (`Server::builder().layer(..)`): request của `hyper` mang extension `TlsConnectInfo<TcpConnectInfo>` ngay trong layer, nên layer đọc được chứng chỉ trước khi vào router.
- Client: `ClientTlsConfig::new().ca_certificate(ca)` cộng `.identity(..)` khi có chứng chỉ; không có `.identity` là client ẩn danh.

Quan sát (một server, một cổng; rút gọn, nguyên văn trong `last-run.txt`):
```
[PASS] Q1 anonymous client reaches Enroll on the shared port: Ok("peer_certs=0 san_node=none ext_node=none")
[PASS] Q1 node-A cert: handler sees SAN via Request::peer_certs() AND layer extension on every RPC over one connection: [..."peer_certs=1 san_node=node-A ext_node=node-A"...]
[PASS] Q1 node-A cert: bidi Connect stream sees the identity: hello peer_certs=1 san_node=node-A ext_node=node-A
[PASS] Q1 concurrent node-A and node-B connections each see their own identity: ...node-A... | ...node-B...
```
`san_node` do handler tự parse SAN `urn:wb:node:<id>` từ chứng chỉ đầu của `peer_certs()`; `ext_node` do layer parse và đặt vào extensions.

Chứng chỉ client không hợp lệ bị từ chối ở TLS, không bị hạ xuống ẩn danh (handler không chạy):
```
cert from another CA:   Err("Unknown: transport error <- ... <- received fatal alert: UnknownCA")            handler_ran=false
expired node cert:      Err("... received fatal alert: CertificateExpired")                                  handler_ran=false
serverAuth-only EKU:    Err("... received fatal alert: UnsupportedCertificate")                              handler_ran=false
[NOTE] no EKU extension at all: TLS layer ACCEPTED it; Ok("peer_certs=1 san_node=node-X ...")
```

Điều rút ra:
1. "Tuỳ chọn" nghĩa là "không có hoặc hợp lệ". Chứng chỉ có mà sai thì cả kết nối hỏng, kể cả khi gọi `Enroll`. Daemon phải mở kênh `Enroll` KHÔNG kèm identity cũ (ví dụ chứng chỉ hết hạn hoặc từ CA cũ sau khi cài lại control plane), nếu không không bao giờ enroll lại được.
2. Với TLS 1.3, lỗi từ chối chứng chỉ client không hiện ở `Endpoint::connect()` mà ở RPC đầu tiên, dưới dạng `Status` mã `Unknown` kèm chuỗi nguyên nhân `received fatal alert: ...`. Code retry của daemon phải đọc chuỗi nguyên nhân này để phân biệt "chứng chỉ bị từ chối" (cần enroll lại, không retry vô hạn) với mất mạng.
3. Verifier TLS chấp nhận chứng chỉ client KHÔNG có extension EKU (webpki coi EKU vắng là "mọi mục đích"). Chứng chỉ có EKU nhưng không có `clientAuth` thì bị từ chối. ADR-0017 điểm 3 viết "Control plane từ chối chứng chỉ client không có `clientAuth`": đúng với chứng chỉ có EKU khác, không đúng với chứng chỉ không có EKU. CA của ta luôn đặt EKU nên không bị khai thác ngay, nhưng nên thêm kiểm tra tường minh ở tầng ứng dụng (đòi EKU có `clientAuth`) như lớp phòng thủ thứ hai.
4. Chứng chỉ gắn với kết nối, không với từng request: mọi request và stream trên một kết nối thấy cùng chứng chỉ. Hệ quả: vô hiệu node hay đổi serial không có tác dụng trên kết nối đang mở nếu chỉ kiểm lúc bắt tay; cần kiểm DB theo từng command và đóng stream, đúng như mục 08 §10 "Kiểm mỗi kết nối và mỗi command".

## Câu 2: allowlist theo method sinh từ descriptor: PASS

Cách làm: `build.rs` biên dịch proto bằng `protox` ra `FileDescriptorSet`, nạp vào `tonic-prost-build` (`compile_fds`) và nhúng cùng descriptor vào binary (`include_bytes!`). `Policy::from_descriptor()` duyệt mọi service và method, lập bảng đường dẫn đầy đủ `/spike.v1.NodeGateway/<Method>` với `Access::CertRequired`, trừ các đường dẫn đầy đủ trong `ANONYMOUS_ALLOWED` (hiện chỉ `/spike.v1.NodeGateway/Enroll`). Khởi động panic nếu một mục allowlist không có trong descriptor. Đường dẫn lạ mặc định `CertRequired` (fail closed). `PolicyLayer` là một `tower::Layer` đặt bằng `Server::layer(..)`.

Dùng tower layer chứ không dùng `tonic::service::Interceptor`. Phần này rút ra từ đọc mã nguồn, không phải từ một lần chạy: `Interceptor` nhận `Request<()>`; extension `GrpcMethod` (tên service và method) chỉ do code client sinh ra đặt (`tonic-build-0.14.10/src/client.rs`), grep không thấy code server đặt nó. Mục 08 §10, ADR-0014 điểm 1 và mục 10 §12 điểm 4 gọi cơ chế này là "interceptor"; cần đổi thành tower layer.

Quan sát (test lặp trên `Policy.methods`, không phải danh sách viết tay; khối này rút gọn, nguyên văn trong `last-run.txt`):
```
[PASS] Q2 CONTROL (layer off): anonymous Echo succeeds, so the layer is what blocks it
[PASS] Q2 anonymous /spike.v1.NodeGateway/Enroll (Anonymous, streaming=false): OK ... handler_runs=1
[PASS] Q2 anonymous /spike.v1.NodeGateway/RenewCertificate (CertRequired, ...): Unauthenticated: client certificate required handler_runs=0
[PASS] Q2 anonymous /spike.v1.NodeGateway/Connect (CertRequired, streaming=true): Unauthenticated: client certificate required handler_runs=0
[PASS] Q2 anonymous /spike.v1.NodeGateway/Echo (CertRequired, ...): Unauthenticated: ... handler_runs=0
[PASS] Q2 anonymous unknown path /spike.v1.NodeGateway/Nope | /other.v1.Svc/Enroll | .../enroll | .../Enroll/x | /Enroll -> UNAUTHENTICATED, no handler
[PASS] Q2 authenticated unknown path -> UNIMPLEMENTED (reaches router)
[PASS] Q2 valid-chain clientAuth cert without urn:wb:node SAN: Echo refused by the layer: Unauthenticated: client certificate has no node identity
```
Mã lỗi khi thiếu chứng chỉ: `UNAUTHENTICATED` (SEC-26 đòi đúng mã này). Handler không chạy cho cuộc gọi bị từ chối (bộ đếm handler giữ nguyên). Mục kiểm chứng "đối chứng" (tắt layer thì client ẩn danh gọi được mọi method) chứng minh layer là thứ chặn.

Lưu ý thiết kế: allowlist phải so đường dẫn đầy đủ, không so tên method ngắn, nếu không service khác có method tên `Enroll` sẽ thành ẩn danh (test `/other.v1.Svc/Enroll` bảo vệ). `Enroll` là `Anonymous`, nên layer không đặt `NodeIdentity` cho `Enroll` kể cả khi client gửi chứng chỉ; handler `Enroll` không được tin chứng chỉ.

## Câu 3: bidi stream, keepalive, idle: PASS (có giới hạn)

API: server `Server::builder().http2_keepalive_interval(Some(..)).http2_keepalive_timeout(Some(..))`; client `Endpoint::http2_keep_alive_interval(..).keep_alive_timeout(..).keep_alive_while_idle(true)`. Cấu hình thử: 10 s interval, 5 s timeout cho test idle, 5 s/5 s cho test đường chết. Giữa hai bên đặt một bộ chuyển TCP viết tay đếm byte và đóng băng được: khi đóng băng nó nuốt byte, giữ socket mở và KHÔNG chuyển tiếp việc đóng (FIN) của bên nào. Lý do: stream idle trên loopback vẫn sống kể cả không có keepalive, nên cần chứng minh keepalive có tác dụng. (Lần chạy đầu của spike này để bộ chuyển tiếp chuyển tiếp FIN cả khi đóng băng, làm kết quả phía client không đáng tin; đã sửa và chạy lại, số liệu dưới đây là của lần chạy lại.)
```
[PASS] Q3 A keepalive 10s/5s: stream survives 35 s idle, server push at 32 s arrives, echo works after: pushed=true echoed=true idle wire bytes up=234 down=279
[PASS] Q3 A: keepalive actually put bytes on the idle wire (HTTP/2 PING): up=234 down=279
[PASS] Q3 B no keepalive: stream also survives 35 s idle on loopback (baseline): pushed=true echoed=true idle wire bytes up=0 down=45
    C (client keepalive only) client saw: Some((10.003331875s, "Unknown: h2 protocol error: ... stream closed because of a broken pipe")); server handler saw stream end: None
    E (server keepalive only) client saw: None; server handler saw stream end: Some(10.042958625s)
    D (no keepalive)          client saw: None; server handler saw stream end: None
[PASS] Q3 C client keepalive 5s/5s only, path frozen: client stream errors within interval+timeout (+slack)
[PASS] Q3 E server keepalive 5s/5s only, path frozen: server handler sees the stream end within interval+timeout (+slack): Some(10.042958625s)
[PASS] Q3 D no keepalive anywhere, path frozen: neither side notices within 30 s: client=None server=None
```
(`down=45` ở B là một message ứng dụng server đẩy lúc 32 s, không phải PING.) Kết luận: keepalive không làm hỏng stream, tạo traffic khi idle (A so với B), và mỗi phía tự phát hiện đường chết sau đúng interval cộng timeout (5 s cộng 5 s: 10,0 s ở client, 10,04 s ở handler server). Không có keepalive thì cả hai phía không bao giờ biết (D, 30 s). Vì vậy cấu hình keepalive phải đặt ở CẢ HAI phía, và vẫn cần heartbeat ứng dụng (ADR-0002 điểm 4).

Ghi chú: khi client tự phát hiện đường chết, `Streaming::message()` trả `Status` mã `Unknown` (không phải `Unavailable`), chuỗi nguyên nhân `... stream closed because of a broken pipe`. Mục 04, 06, 09 và ADR-0002 hiện không viết gì dựa vào mã `Unavailable` của gRPC (đã grep), nên đây là điều cần ghi thêm cho code reconnect của daemon, không phải sửa sai: coi mọi kết thúc stream không phải `OK` là cần nối lại.

Giới hạn: giá trị 10 s/5 s không phải giá trị sản phẩm (ADR-0002 điểm 4: keepalive 60 s trở lên, heartbeat ứng dụng 15 s); idle 10 phút chưa chạy; edge thật (nginx `grpc_read_timeout` 60 s, Cloudflare) chưa có. SP-04 còn phải đo 10 phút im lặng qua proxy.

## Câu 4: giới hạn kích thước message: PASS về khả năng, mã lỗi khác tài liệu

Nguồn (`tonic-0.14.10/src/codec/mod.rs`): `DEFAULT_MAX_RECV_MESSAGE_SIZE = 4 * 1024 * 1024` (4 194 304), `DEFAULT_MAX_SEND_MESSAGE_SIZE = usize::MAX` (không giới hạn encode). Giới hạn so với độ dài message protobuf đã mã hoá, không tính 5 byte tiền tố gRPC. Đúng bằng giới hạn thì qua; hơn 1 byte thì lỗi.

Cách đặt (theo từng service, không theo `Server::builder`):
- Server: `NodeGatewayServer::new(svc).max_decoding_message_size(n).max_encoding_message_size(n)`.
- Client: `NodeGatewayClient::new(channel).max_decoding_message_size(n).max_encoding_message_size(n)`.
- Service nào thêm vào router mà không gọi hai hàm này nhận mặc định: decode 4 MiB, encode không giới hạn.

Quan sát:
```
[PASS] defaults: message of exactly 4 MiB (4194304) passes both directions
[PASS] defaults: 4 MiB + 1 byte rejected by server decode: OutOfRange: Error, decoded message length too large: found 4194305 bytes, the limit is: 4194304 bytes   (handler not run)
[PASS] defaults: server encode is unlimited (5 MiB response went out)
[PASS] defaults: client decode limit is 4 MiB: OutOfRange: Error, decoded message length too large: found 5242880 bytes, the limit is: 4194304 bytes
[PASS] explicit 1 MiB: exactly 1 MiB passes
[PASS] explicit: server decode limit refuses 1 MiB + 1: OutOfRange ... (handler not run)
[PASS] explicit: server ENCODE limit 1 MiB refuses a 2 MiB response; client sees OutOfRange: Error, encoded message length too large: found 2097152 bytes, the limit is: 1048576 bytes
[PASS] explicit: client DECODE limit 1 MiB refuses a 2 MiB response: OutOfRange
[NOTE] client-side encode overflow on a UNARY call surfaces as code Some(Internal), NOT OUT_OF_RANGE
[NOTE] bidi with CLIENT encode limit 1 MiB: client sees Err("Internal: h2 protocol error: error reading a body from connection <- ... stream error sent by user")
[PASS] bidi Connect: oversized message ends the stream with OUT_OF_RANGE; earlier small message was delivered
[PASS] bidi Connect: nothing more is delivered after the error: Ok(None)
```
Tóm tắt mã lỗi:
- Server decode vượt, server encode vượt, client decode vượt: `OUT_OF_RANGE` (`tonic::Code::OutOfRange`), không phải `RESOURCE_EXHAUSTED`.
- Client encode vượt: cuộc gọi lỗi và handler server không chạy (test đo được điều này; việc "không byte nào của message được gửi" không được đo trực tiếp). `Status` client nhận là `INTERNAL` ("h2 protocol error: ... stream error sent by user"), vì lỗi encode làm hỏng body của h2 stream. Daemon phải tự kiểm kích thước trước khi gửi (mục 06 §10 đã chia batch 1 MiB), không dựa vào mã lỗi này.
- Trên bidi stream: message quá lớn làm `Streaming::message()` phía handler trả lỗi `OUT_OF_RANGE`. Trong spike, handler chuyển lỗi đó cho client rồi dừng; client nhận `OUT_OF_RANGE` và sau đó không nhận gì thêm (`Ok(None)`). Quan sát được là: trong spike, một message quá lớn kết thúc phiên `Connect`. Việc handler có thể đọc tiếp sau lỗi decode không được thử. Daemon phải không gửi message quá lớn (spool đã chia batch).

## Câu 5: verifier chuẩn của rustls, hostname, EKU: PASS

Cách: client dựng bằng `ClientTlsConfig::new().ca_certificate(pinned_ca)` và KHÔNG gọi `.domain_name()` (nếu gọi thì tên miền ghi đè host của URL). `tonic` 0.14.10 dựng `rustls::ClientConfig` với `with_root_certificates(roots)` (verifier `WebPkiServerVerifier` mặc định), roots chỉ gồm CA ghim vì không bật `tls-native-roots`/`tls-webpki-roots`. Không dùng verifier tuỳ biến, không so fingerprint. Server cert từ CA riêng (rcgen), P-256.
```
[PASS] DNS SAN localhost, URL https://localhost: Ok
[PASS] IP SAN 127.0.0.1, URL https://127.0.0.1: Ok
[PASS] SAN mismatch (other.example, 10.9.9.9) vs URL 127.0.0.1: Err(... certificate not valid for name "127.0.0.1"; certificate is only valid for DnsName("other.example") or IpAddress(10.9.9.9))
[PASS] IP-only SAN vs URL host localhost: Err(... certificate not valid for name "localhost"; certificate is only valid for IpAddress(127.0.0.1))
[PASS] right SANs but EKU clientAuth only: Err(... certificate does not allow extended key usage for server authentication, allows client authentication)
[PASS] real node cert (urn:wb:node SAN, clientAuth) as server cert: Err(... does not allow extended key usage for server authentication, allows client authentication)
[NOTE] right SANs, no EKU extension (record only): ACCEPTED by webpki (absent EKU = any purpose)
[PASS] right SANs + serverAuth but signed by another private CA: Err(... invalid peer certificate: UnknownIssuer)
[PASS] right SANs + serverAuth, expired: Err(... certificate expired ...)
```
Điều rút ra:
- Hostname, EKU `serverAuth`, chuỗi tới CA ghim và hạn đều do verifier chuẩn kiểm. Chứng chỉ node (`clientAuth` only) không dùng được làm chứng chỉ server, kể cả khi SAN khớp host (case 5 đặt SAN đúng để loại nguyên nhân tên).
- Chứng chỉ server KHÔNG có EKU vẫn được chấp nhận. Luật PKI cần: CA của control plane luôn đặt EKU `serverAuth` cho chứng chỉ server (và `clientAuth` cho chứng chỉ node); thêm vào test của CA (SEC-36).
- IP và DNS là hai loại SAN riêng: chứng chỉ chỉ có IP SAN không khớp URL dùng tên DNS và ngược lại. `WB_NODE_GATEWAY_URL` phải khớp loại SAN mà chứng chỉ server được cấp.

## Phát hiện thêm

- RPC tên `Connect` (mục 06 §13) va chạm với hàm `connect(dst)` mà `tonic-build` sinh cho client khi bật transport: `error[E0592]: duplicate definitions with name connect`. Cách giải trong spike: `tonic_prost_build::configure().build_transport(false)`, rồi dựng channel bằng `Endpoint` và `NodeGatewayClient::new(channel)`. Cách khác là đổi tên RPC (đổi hợp đồng, không khuyến nghị). Cấu hình `build.rs` của `wb-proto` phải ghi điều này.
- Không có `protoc` trên máy; `protox` (thuần Rust) thay được và còn cho `FileDescriptorSet` dùng được cho allowlist ở câu 2 và cho check CI-05 nếu không dùng `buf`.

## Sửa tài liệu cần làm

Tôi không sửa các file này (ngoài phạm vi); người giữ file quyết định.

1. `docs/p0/01-system-context-deployment.md` §7 mục 5: bỏ dòng **Chưa xác minh** về client auth tuỳ chọn và `peer_certs`; ghi "đã xác minh bởi SP-03 với `tonic` 0.14.10"; đổi chữ "bộ lọc" thành tower layer; thêm câu: chứng chỉ client sai bị từ chối ở TLS kể cả với `Enroll`, nên `wb-daemon enroll` kết nối không kèm identity. Mục 01 §5.3 không đổi (không thêm listener).
2. `docs/p0/08-security-sandbox.md` §10 mục "Listener": bỏ **Chưa xác minh** và câu "nếu không có, `Enroll` dùng cổng riêng"; đổi "interceptor" thành tower layer sinh allowlist từ descriptor; thêm kiểm tra ứng dụng cho EKU `clientAuth` có mặt (verifier chấp nhận chứng chỉ không có EKU) và nêu EKU phải luôn có trong chứng chỉ server. Mục "Kiểm mỗi kết nối và mỗi command": thêm rằng chứng chỉ gắn với kết nối, không với request. SEC-26 (mục 15): thêm ca test đường dẫn lạ, chứng chỉ không có SAN node, `Enroll` với chứng chỉ sai.
3. `docs/adr/0014-enroll-without-client-certificate.md`: dòng **Chưa xác minh** ở Context đã được xác minh; Decision 1 "interceptor" nên đọc là tower layer; ghi kết quả SP-03. (ADR đã accepted, điều kiện spike; sửa theo quy trình ADR.)
4. `docs/adr/0017-pki-enrollment-and-certificate-rules.md` điểm 2 và 3: bổ sung rằng chứng chỉ không có EKU vẫn qua verifier TLS, nên CA luôn đặt EKU và tầng ứng dụng kiểm `clientAuth`.
5. `docs/p0/06-event-protocol.md` §10, hàng "Message gRPC tối đa": mã lỗi là `OUT_OF_RANGE` (không phải `RESOURCE_EXHAUSTED`) khi vượt decode hoặc encode; client encode vượt hiện ra là `INTERNAL`; mặc định `tonic` 0.14: decode 4 MiB, encode không giới hạn; bỏ **Chưa xác minh**; ghi "đặt bằng `max_decoding_message_size` và `max_encoding_message_size` trên từng service server và client; service thiếu hai lệnh gọi này nhận mặc định". Cũng ở §10: message vượt trên stream `Connect` giết cả phiên. Các `RESOURCE_EXHAUSTED` khác của mục 06 (quota, upload) là mã ứng dụng và không đổi.
6. `docs/p0/06-event-protocol.md` §13 (dòng `Connect(stream DaemonMessage) ...`), và tài liệu hoặc ticket dựng `wb-proto` (mục 02): ghi va chạm tên `Connect` và `build_transport(false)`.
7. `docs/p0/10-implementation-plan-acceptance-tests.md` §4 SP-03 và §11.2 hàng "`tonic` không cho client auth tuỳ chọn": ghi kết quả "đạt", rủi ro đóng; §12 điểm 4 đổi "Interceptor" thành tower layer. Cũng ghi spike chạy trên macOS, cần chạy lại trên Linux.
8. `docs/p0/00-gaps.md` ĐX-50, `00-overview.md` dòng 83 và 187, `00-traceability.md`: trạng thái "điều kiện spike SP-03" chuyển thành đã thoả (nếu PM đồng ý).
9. Ghi thêm (không phải sửa sai; các mục 04, 06, 09 hiện không dựa vào mã `Unavailable`): ở mục reconnect của `docs/p0/04-daemon-worker-process.md` hoặc `09-error-handling-observability.md`, ghi rằng lỗi transport và keepalive tới client là `Status` mã `Unknown`, và chứng chỉ client bị từ chối hiện ở RPC đầu tiên với `received fatal alert`; keepalive đặt ở cả hai phía.
10. Không có sửa cho ADR-0002 điểm 2 và 4 ngoài các điểm trên; keepalive 60 s trở lên chưa thử trong spike này.
