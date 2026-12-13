#ifndef OPENCODER_EBPF_COMMON_H
#define OPENCODER_EBPF_COMMON_H

#include <linux/bpf.h>
#include <linux/types.h>

#ifndef SEC
#define SEC(NAME) __attribute__((section(NAME), used))
#endif

#ifndef __always_inline
#define __always_inline inline __attribute__((always_inline))
#endif

#ifndef __uint
#define __uint(name, val) int (*name)[val]
#endif

#ifndef __type
#define __type(name, val) typeof(val) *name
#endif

#ifndef IPPROTO_TCP
#define IPPROTO_TCP 6
#endif

#ifndef IPPROTO_ICMP
#define IPPROTO_ICMP 1
#endif

#ifndef IPPROTO_UDP
#define IPPROTO_UDP 17
#endif

#ifndef IPPROTO_ICMPV6
#define IPPROTO_ICMPV6 58
#endif

#ifndef ETH_P_IP
#define ETH_P_IP 0x0800
#endif

#ifndef ETH_P_IPV6
#define ETH_P_IPV6 0x86DD
#endif

#ifndef SOCK_STREAM
#define SOCK_STREAM 1
#endif

#ifndef SOCK_DGRAM
#define SOCK_DGRAM 2
#endif

#ifndef AF_INET
#define AF_INET 2
#endif

#ifndef AF_INET6
#define AF_INET6 10
#endif

#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
#define bpf_htons(x) __builtin_bswap16(x)
#define bpf_ntohs(x) __builtin_bswap16(x)
#define bpf_htonl(x) __builtin_bswap32(x)
#define bpf_ntohl(x) __builtin_bswap32(x)
#else
#define bpf_htons(x) (x)
#define bpf_ntohs(x) (x)
#define bpf_htonl(x) (x)
#define bpf_ntohl(x) (x)
#endif

/* Minimal BPF helper signatures (self-contained, zero libbpf-dev dependency) */
static void *(*bpf_map_lookup_elem)(void *map, const void *key) = (void *)1;
static long (*bpf_map_update_elem)(void *map, const void *key, const void *value, __u64 flags) = (void *)2;
static long (*bpf_map_delete_elem)(void *map, const void *key) = (void *)3;
static __u64 (*bpf_ktime_get_ns)(void) = (void *)5;
static __u64 (*bpf_get_current_pid_tgid)(void) = (void *)14;
static __u64 (*bpf_get_current_uid_gid)(void) = (void *)15;
static long (*bpf_get_current_comm)(void *buf, __u32 size_of_buf) = (void *)16;
static long (*bpf_skb_load_bytes)(const void *skb, __u32 offset, void *to, __u32 len) = (void *)26;
static __u64 (*bpf_get_socket_cookie)(void *ctx) = (void *)46;
static __u32 (*bpf_get_socket_uid)(const struct __sk_buff *skb) = (void *)47;
static long (*bpf_sock_ops_cb_flags_set)(struct bpf_sock_ops *bpf_sock, int argval) = (void *)59;
static void *(*bpf_ringbuf_reserve)(void *ringbuf, __u64 size, __u64 flags) = (void *)131;
static void (*bpf_ringbuf_submit)(void *data, __u64 flags) = (void *)132;

/* Operator egress modes */
#define POLICY_MODE_FULL     0U
#define POLICY_MODE_DENY_ALL 1U
#define POLICY_MODE_ENFORCED 2U

/* Policy feature flags */
#define FLAG_ALLOW_DNS          (1U << 0)
#define FLAG_BLOCK_PRIVATE_SSRF (1U << 1)
#define FLAG_BLOCK_QUIC         (1U << 2)
#define FLAG_L7_ENABLED         (1U << 3)
#define FLAG_ALLOW_LOOPBACK     (1U << 4)
#define FLAG_AUDIT_ALLOW        (1U << 5)

/* L4 LPM rule action & proto bitmask */
#define L4_RULE_ACTION_ALLOW     1U
#define L4_RULE_ACTION_DENY_SSRF 2U

#define L4_PROTO_TCP (1U << 0)
#define L4_PROTO_UDP (1U << 1)

#define MAX_L4_PORT_RANGES 32

/* Audit actions & reasons */
#define AUDIT_ACTION_ALLOW    1U
#define AUDIT_ACTION_DENY     2U
#define AUDIT_ACTION_REDIRECT 3U

#define AUDIT_REASON_NONE             0U
#define AUDIT_REASON_DENY_ALL         1U
#define AUDIT_REASON_BLOCK_QUIC       2U
#define AUDIT_REASON_BLOCK_SSRF       3U
#define AUDIT_REASON_NO_L4_RULE       4U
#define AUDIT_REASON_PORT_NOT_ALLOWED 5U
#define AUDIT_REASON_PROTO_MISMATCH   6U
#define AUDIT_REASON_L4_ALLOW         7U
#define AUDIT_REASON_DNS_ALLOW        8U
#define AUDIT_REASON_L7_REDIRECT      9U
#define AUDIT_REASON_LOOPBACK_ALLOW   10U
#define AUDIT_REASON_UNSUPPORTED_PROTO 11U

struct op_policy_val {
    __u32 mode;
    __u32 flags;
    __u16 l7_redirect_port;
    __u16 l7_redirect_port6;
    __u32 _reserved;
};

struct lpm_v4_key {
    __u32 prefixlen;
    __u32 uid_be;
    __u32 addr;
};

struct lpm_v6_key {
    __u32 prefixlen;
    __u32 uid_be;
    __u32 addr[4];
};

struct l4_port_range {
    __u16 start;
    __u16 end;
};

struct l4_rule_val {
    __u8 action;
    __u8 proto_mask;
    __u8 allow_all_ports;
    __u8 range_count;
    struct l4_port_range ranges[MAX_L4_PORT_RANGES];
};

struct orig_dst_val {
    __u32 uid;
    __u32 pid;
    __u8 family;
    __u8 _pad;
    __u16 orig_port;
    __u32 orig_ip[4];
    __u64 sock_cookie;
    char comm[16];
};

struct audit_event {
    __u64 ts_ns;
    __u32 uid;
    __u32 pid;
    __u8 family;
    __u8 proto;
    __u8 action;
    __u8 reason;
    __u16 dst_port;
    __u16 _pad;
    __u32 dst_ip[4];
    char comm[16];
};

/* Client (local_ip, local_port) tuple recorded by sockops for race-free L7 accept() lookup */
struct peer_tuple_key {
    __u32 family;      /* 4 = IPv4, 6 = IPv6 */
    __u16 client_port; /* host byte order */
    __u16 _pad;
    __u32 client_ip[4];
};

#endif /* OPENCODER_EBPF_COMMON_H */
