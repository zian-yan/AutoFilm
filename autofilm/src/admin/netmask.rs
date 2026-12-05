//! 极简 CIDR 匹配：只服务「可信反向代理」判断，不引入 `ipnet` 依赖。
//!
//! 支持的写法与常见运维习惯一致：
//! - 单个 IPv4 / IPv6 地址（等价 `/32`、`/128`）；
//! - `10.0.0.0/8`、`172.18.0.0/16`、`fd00::/8` 这类带前缀长度的网段；
//! - IPv4-mapped IPv6（`::ffff:172.18.0.2`）在两侧都会被折叠成 IPv4 再比较。

use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    addr: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }

        let (addr, prefix) = match text.split_once('/') {
            Some((addr, prefix)) => {
                let addr: IpAddr = addr.trim().parse().ok()?;
                let prefix: u8 = prefix.trim().parse().ok()?;
                // 前缀长度按**折叠后**的地址族判断：`::ffff:10.0.0.0/8` 会被当成
                // IPv4 /8 处理，`/112` 这种 IPv6 长度则直接判非法（含义不明确）。
                let max = if unmap(addr).is_ipv4() { 32 } else { 128 };
                if prefix > max {
                    return None;
                }
                (unmap(addr), prefix)
            }
            None => {
                let addr = unmap(text.parse().ok()?);
                let prefix = if addr.is_ipv4() { 32 } else { 128 };
                (addr, prefix)
            }
        };

        Some(Self { addr, prefix })
    }

    /// 批量解析；任一项非法即返回出错的下标与原文，便于在校验里定位字段。
    pub fn parse_all<'a, I>(items: I) -> Result<Vec<Cidr>, (usize, &'a str)>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut parsed = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            match Cidr::parse(item) {
                Some(cidr) => parsed.push(cidr),
                None => return Err((index, item)),
            }
        }
        Ok(parsed)
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = unmap(ip);
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                mask_v4(u32::from(ip), self.prefix) == mask_v4(u32::from(net), self.prefix)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                mask_v6(u128::from(ip), self.prefix) == mask_v6(u128::from(net), self.prefix)
            }
            _ => false,
        }
    }
}

/// 把 IPv4-mapped IPv6 折叠回 IPv4，避免同一地址在两种写法下比较失败。
fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(addr) => match addr.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(addr),
        },
        other => other,
    }
}

fn mask_v4(value: u32, prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        value & (u32::MAX << (32 - u32::from(prefix)))
    }
}

fn mask_v6(value: u128, prefix: u8) -> u128 {
    if prefix == 0 {
        0
    } else {
        value & (u128::MAX << (128 - u32::from(prefix)))
    }
}

/// 转发链判定：从最右端（TCP 对端）往左走，跳过可信代理，返回第一个不可信的跳。
///
/// `chain` 是 `X-Forwarded-For` 的原始顺序（最左 = 最初的客户端）。
pub fn client_from_chain(peer: IpAddr, chain: &[IpAddr], trusted: &[Cidr]) -> IpAddr {
    let mut client = peer;
    for hop in chain.iter().rev() {
        if !trusted.iter().any(|cidr| cidr.contains(client)) {
            break;
        }
        client = *hop;
    }
    client
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cidr(text: &str) -> Cidr {
        Cidr::parse(text).unwrap_or_else(|| panic!("`{text}` 应能解析"))
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("ip 应能解析")
    }

    #[test]
    fn parses_single_address_and_network() {
        assert!(cidr("10.0.0.1").contains(ip("10.0.0.1")));
        assert!(!cidr("10.0.0.1").contains(ip("10.0.0.2")));
        assert!(cidr("10.0.0.0/8").contains(ip("10.255.1.2")));
        assert!(!cidr("10.0.0.0/8").contains(ip("11.0.0.1")));
        assert!(cidr("0.0.0.0/0").contains(ip("203.0.113.9")));
        assert!(cidr("fd00::/8").contains(ip("fd12:3456::1")));
        assert!(!cidr("fd00::/8").contains(ip("fe80::1")));
        assert!(cidr("::1").contains(ip("::1")));
    }

    #[test]
    fn folds_ipv4_mapped_v6_on_both_sides() {
        assert!(cidr("172.18.0.0/16").contains(ip("::ffff:172.18.0.2")));
        assert!(cidr("::ffff:172.18.0.0/16").contains(ip("172.18.0.2")));
        // 长度按折叠后的 IPv4 解释，`/112` 这类 IPv6 长度含义不明确，直接拒绝。
        assert!(Cidr::parse("::ffff:172.18.0.0/112").is_none());
    }

    #[test]
    fn rejects_garbage() {
        for text in [
            "",
            " ",
            "10.0.0.0/33",
            "::/129",
            "not-an-ip",
            "10.0.0.0/",
            "/8",
        ] {
            assert!(Cidr::parse(text).is_none(), "`{text}` 不应被接受");
        }
    }

    #[test]
    fn reports_the_offending_entry() {
        let err = Cidr::parse_all(["10.0.0.0/8", "bad"]).unwrap_err();
        assert_eq!(err, (1, "bad"));
    }

    #[test]
    fn walks_forwarded_chain_from_the_right() {
        let trusted = vec![cidr("172.18.0.0/16")];
        let chain = vec![ip("203.0.113.9"), ip("172.18.0.1")];

        // 对端是可信代理，链上最后一个跳也是可信代理 → 取最左侧真实客户端。
        assert_eq!(
            client_from_chain(ip("172.18.0.2"), &chain, &trusted),
            ip("203.0.113.9")
        );

        // 对端不在可信表内：整个头都不采信。
        assert_eq!(
            client_from_chain(ip("192.168.1.5"), &chain, &trusted),
            ip("192.168.1.5")
        );

        // 可信表为空：一律使用对端地址。
        assert_eq!(
            client_from_chain(ip("172.18.0.2"), &chain, &[]),
            ip("172.18.0.2")
        );

        // 链中间出现不可信的跳时，就在那一跳停下，不再往左采信。
        let chain = vec![ip("1.2.3.4"), ip("172.18.0.1")];
        assert_eq!(
            client_from_chain(ip("172.18.0.2"), &chain, &trusted),
            ip("1.2.3.4")
        );
    }
}
