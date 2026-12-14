# 0019: Bỏ đường lùi unary `Poll`/`Report` khỏi P0

Status: accepted (PM, 2026-12-14, ĐX-63). Thay ADR-0002 điểm 6. Mạng chặn stream lâu dài không được hỗ trợ trong P0 trừ khi SP-04 hoặc một bản sau thêm lại đường lùi
Ticket: P0 Architecture Deep Dive, review lần 1 (F-19)

## Context
- ADR-0002 điểm 6 thêm RPC `Poll` và `Report` làm đường lùi khi stream dài bị cắt. Chính ADR-0002 Consequences ghi đường này vẫn là gRPC trên HTTP/2, nên không cứu proxy chỉ có HTTP/1.1.
- Mục 10 không có test nào cho đường này; giữ nó là thêm một đường giao thức không được kiểm.

## Decision
1. P0 chỉ có đường `Connect` (bidi stream). Không có `Poll`, `Report`, không có khoá `transport` trong `daemon.toml`.
2. Tên `Poll` và `Report` được ghi là dành riêng trong chú thích của service `NodeGateway` (`workbench.node.v1`). Protobuf không có `reserved` cho service, và RPC không có số; thêm một RPC về sau là thay đổi cộng thêm theo mục 06 §9.
3. Proxy cắt stream im lặng đã được xử lý bằng heartbeat ở tầng ứng dụng mỗi 15 s (ADR-0002 điểm 4) và reconnect có backoff.

## Consequences
- Dễ hơn: một đường giao thức, một bộ test.
- Khó hơn: mạng cắt stream dài một cách định kỳ chỉ còn reconnect; trễ command tăng trong lúc nối lại.
- Rollback: thêm lại hai RPC là thay đổi cộng thêm trong v1 (mục 06 §9); không đổi dữ liệu.
- Local và hosted như nhau.

## Alternatives
- Giữ `Poll`/`Report` và viết test: tốn công cho một đường không cứu được trường hợp HTTP/1.1.
- JSON transcoding trên HTTP/1.1: cứu được proxy cũ, nhưng chưa có nhu cầu trong P0.
