#ifndef OPENCODER_EBPF_EVAL_H
#define OPENCODER_EBPF_EVAL_H

#include "maps.h"

struct eval_req {
    __u32 uid;
    __u32 ip[4];
    __u16 port;
    __u8 proto;
    __u8 family;
    __u8 is_connect;
};

static __always_inline int is_loopback_v4(__u32 ip4_be) {
    return (ip4_be & bpf_htonl(0xff000000U)) == bpf_htonl(0x7f000000U);
}

static __always_inline int is_loopback_v6(const __u32 ip6[4]) {
    return ip6[0] == 0 && ip6[1] == 0 && ip6[2] == 0 && ip6[3] == bpf_htonl(1U);
}

static __always_inline int is_ipv4_mapped_v6(const __u32 ip6[4]) {
    return ip6[0] == 0 && ip6[1] == 0 && ip6[2] == bpf_htonl(0x0000ffffU);
}

static __always_inline void emit_audit(const struct eval_req *req, __u8 action, __u8 reason) {
    struct audit_event *ev = bpf_ringbuf_reserve(&OP_AUDIT_RINGBUF, sizeof(*ev), 0);
    if (!ev)
        return;
    ev->ts_ns = bpf_ktime_get_ns();
    ev->uid = req->uid;
    ev->pid = (__u32)(bpf_get_current_pid_tgid() >> 32);
    ev->family = req->family;
    ev->proto = req->proto;
    ev->action = action;
    ev->reason = reason;
    ev->dst_port = req->port;
    ev->_pad = 0;
    ev->dst_ip[0] = req->ip[0];
    ev->dst_ip[1] = req->ip[1];
    ev->dst_ip[2] = req->ip[2];
    ev->dst_ip[3] = req->ip[3];
    bpf_get_current_comm(ev->comm, sizeof(ev->comm));
    bpf_ringbuf_submit(ev, 0);
}

static __always_inline int port_matches_rule(const struct l4_rule_val *rule, __u16 port) {
    if (rule->allow_all_ports)
        return 1;
    __u8 count = rule->range_count;
    if (count > MAX_L4_PORT_RANGES)
        count = MAX_L4_PORT_RANGES;
    for (int i = 0; i < MAX_L4_PORT_RANGES; i++) {
        if (i >= count)
            break;
        if (port >= rule->ranges[i].start && port <= rule->ranges[i].end)
            return 1;
    }
    return 0;
}

static __always_inline __u8 resolve_connect_proto(struct bpf_sock_addr *ctx) {
    if (ctx->protocol == IPPROTO_TCP || (ctx->protocol == 0 && ctx->type == SOCK_STREAM))
        return IPPROTO_TCP;
    if (ctx->protocol == IPPROTO_UDP || (ctx->protocol == 0 && ctx->type == SOCK_DGRAM))
        return IPPROTO_UDP;
    return (__u8)ctx->protocol;
}

static __always_inline int maybe_redirect_l7_v4(
    struct bpf_sock_addr *ctx,
    const struct op_policy_val *policy,
    const struct eval_req *req
) {
    if (!(policy->flags & FLAG_L7_ENABLED) || policy->l7_redirect_port == 0)
        return 0;
    __u16 dst_port = req->port;
    __u8 *enabled = bpf_map_lookup_elem(&OP_L7_PORTS, &dst_port);
    if (!enabled || *enabled == 0)
        return 0;

    __u64 cookie = bpf_get_socket_cookie(ctx);
    struct orig_dst_val meta = {};
    meta.uid = req->uid;
    meta.pid = (__u32)(bpf_get_current_pid_tgid() >> 32);
    meta.family = 4;
    meta.orig_port = dst_port;
    meta.orig_ip[0] = req->ip[0];
    meta.sock_cookie = cookie;
    bpf_get_current_comm(meta.comm, sizeof(meta.comm));
    bpf_map_update_elem(&OP_ORIG_DST_MAP, &cookie, &meta, BPF_ANY);

    ctx->user_ip4 = bpf_htonl(0x7f000001U);
    ctx->user_port = bpf_htons(policy->l7_redirect_port);
    emit_audit(req, AUDIT_ACTION_REDIRECT, AUDIT_REASON_L7_REDIRECT);
    return 1;
}

static __always_inline int maybe_redirect_l7_v6(
    struct bpf_sock_addr *ctx,
    const struct op_policy_val *policy,
    const struct eval_req *req,
    int is_v4_mapped
) {
    if (!(policy->flags & FLAG_L7_ENABLED) || policy->l7_redirect_port6 == 0)
        return 0;
    __u16 dst_port = req->port;
    __u8 *enabled = bpf_map_lookup_elem(&OP_L7_PORTS, &dst_port);
    if (!enabled || *enabled == 0)
        return 0;

    __u64 cookie = bpf_get_socket_cookie(ctx);
    struct orig_dst_val meta = {};
    meta.uid = req->uid;
    meta.pid = (__u32)(bpf_get_current_pid_tgid() >> 32);
    meta.family = is_v4_mapped ? 4 : 6;
    meta.orig_port = dst_port;
    if (is_v4_mapped) {
        meta.orig_ip[0] = req->ip[3];
    } else {
        meta.orig_ip[0] = req->ip[0];
        meta.orig_ip[1] = req->ip[1];
        meta.orig_ip[2] = req->ip[2];
        meta.orig_ip[3] = req->ip[3];
    }
    meta.sock_cookie = cookie;
    bpf_get_current_comm(meta.comm, sizeof(meta.comm));
    bpf_map_update_elem(&OP_ORIG_DST_MAP, &cookie, &meta, BPF_ANY);

    if (is_v4_mapped) {
        ctx->user_ip6[0] = 0;
        ctx->user_ip6[1] = 0;
        ctx->user_ip6[2] = bpf_htonl(0x0000ffffU);
        ctx->user_ip6[3] = bpf_htonl(0x7f000001U);
    } else {
        ctx->user_ip6[0] = 0;
        ctx->user_ip6[1] = 0;
        ctx->user_ip6[2] = 0;
        ctx->user_ip6[3] = bpf_htonl(1U);
    }
    ctx->user_port = bpf_htons(policy->l7_redirect_port6);
    emit_audit(req, AUDIT_ACTION_REDIRECT, AUDIT_REASON_L7_REDIRECT);
    return 1;
}

static __always_inline int eval_v4(
    struct bpf_sock_addr *ctx,
    const struct op_policy_val *policy,
    const struct eval_req *req
) {
    if (policy->mode == POLICY_MODE_FULL)
        return 1;

    if (policy->mode == POLICY_MODE_DENY_ALL) {
        if ((policy->flags & FLAG_ALLOW_LOOPBACK) && is_loopback_v4(req->ip[0])) {
            if (policy->flags & FLAG_AUDIT_ALLOW)
                emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_LOOPBACK_ALLOW);
            return 1;
        }
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_DENY_ALL);
        return 0;
    }

    if (req->proto != IPPROTO_TCP && req->proto != IPPROTO_UDP) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_UNSUPPORTED_PROTO);
        return 0;
    }

    if (req->proto == IPPROTO_UDP && req->port == 443 && (policy->flags & FLAG_BLOCK_QUIC)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_QUIC);
        return 0;
    }

    if (req->port == 53 && (policy->flags & FLAG_ALLOW_DNS)) {
        if (policy->flags & FLAG_AUDIT_ALLOW)
            emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_DNS_ALLOW);
        return 1;
    }

    struct lpm_v4_key key = {
        .prefixlen = 64,
        .uid_be = bpf_htonl(req->uid),
        .addr = req->ip[0],
    };
    struct l4_rule_val *rule = bpf_map_lookup_elem(&OP_L4_ALLOW_V4, &key);
    if (rule && rule->action == L4_RULE_ACTION_DENY_SSRF) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_SSRF);
        return 0;
    }

    if (req->is_connect && req->proto == IPPROTO_TCP) {
        if (maybe_redirect_l7_v4(ctx, policy, req))
            return 1;
    }

    if (!rule || rule->action != L4_RULE_ACTION_ALLOW) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_NO_L4_RULE);
        return 0;
    }

    __u8 need_mask = (req->proto == IPPROTO_TCP) ? L4_PROTO_TCP : L4_PROTO_UDP;
    if (!(rule->proto_mask & need_mask)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_PROTO_MISMATCH);
        return 0;
    }

    if (!port_matches_rule(rule, req->port)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_PORT_NOT_ALLOWED);
        return 0;
    }

    if (policy->flags & FLAG_AUDIT_ALLOW)
        emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_L4_ALLOW);
    return 1;
}

static __always_inline int eval_v6(
    struct bpf_sock_addr *ctx,
    const struct op_policy_val *policy,
    const struct eval_req *req
) {
    if (policy->mode == POLICY_MODE_FULL)
        return 1;

    int v4_mapped = is_ipv4_mapped_v6(req->ip);

    if (policy->mode == POLICY_MODE_DENY_ALL) {
        int is_lo = v4_mapped ? is_loopback_v4(req->ip[3]) : is_loopback_v6(req->ip);
        if ((policy->flags & FLAG_ALLOW_LOOPBACK) && is_lo) {
            if (policy->flags & FLAG_AUDIT_ALLOW)
                emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_LOOPBACK_ALLOW);
            return 1;
        }
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_DENY_ALL);
        return 0;
    }

    if (req->proto != IPPROTO_TCP && req->proto != IPPROTO_UDP) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_UNSUPPORTED_PROTO);
        return 0;
    }

    if (req->proto == IPPROTO_UDP && req->port == 443 && (policy->flags & FLAG_BLOCK_QUIC)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_QUIC);
        return 0;
    }

    if (req->port == 53 && (policy->flags & FLAG_ALLOW_DNS)) {
        if (policy->flags & FLAG_AUDIT_ALLOW)
            emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_DNS_ALLOW);
        return 1;
    }

    struct l4_rule_val *rule = (void *)0;
    if (v4_mapped) {
        struct lpm_v4_key k4 = {
            .prefixlen = 64,
            .uid_be = bpf_htonl(req->uid),
            .addr = req->ip[3],
        };
        rule = bpf_map_lookup_elem(&OP_L4_ALLOW_V4, &k4);
    } else {
        struct lpm_v6_key k6 = {
            .prefixlen = 160,
            .uid_be = bpf_htonl(req->uid),
            .addr = { req->ip[0], req->ip[1], req->ip[2], req->ip[3] },
        };
        rule = bpf_map_lookup_elem(&OP_L4_ALLOW_V6, &k6);
    }

    if (rule && rule->action == L4_RULE_ACTION_DENY_SSRF) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_BLOCK_SSRF);
        return 0;
    }

    if (req->is_connect && req->proto == IPPROTO_TCP) {
        if (maybe_redirect_l7_v6(ctx, policy, req, v4_mapped))
            return 1;
    }

    if (!rule || rule->action != L4_RULE_ACTION_ALLOW) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_NO_L4_RULE);
        return 0;
    }

    __u8 need_mask = (req->proto == IPPROTO_TCP) ? L4_PROTO_TCP : L4_PROTO_UDP;
    if (!(rule->proto_mask & need_mask)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_PROTO_MISMATCH);
        return 0;
    }

    if (!port_matches_rule(rule, req->port)) {
        emit_audit(req, AUDIT_ACTION_DENY, AUDIT_REASON_PORT_NOT_ALLOWED);
        return 0;
    }

    if (policy->flags & FLAG_AUDIT_ALLOW)
        emit_audit(req, AUDIT_ACTION_ALLOW, AUDIT_REASON_L4_ALLOW);
    return 1;
}

#endif /* OPENCODER_EBPF_EVAL_H */
