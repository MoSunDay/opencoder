#include "eval.h"

SEC("cgroup/connect4")
int op_connect4(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip4, 0, 0, 0 },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = resolve_connect_proto(ctx),
        .family = 4,
        .is_connect = 1,
    };
    return eval_v4(ctx, policy, &req);
}

SEC("cgroup/connect6")
int op_connect6(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip6[0], ctx->user_ip6[1], ctx->user_ip6[2], ctx->user_ip6[3] },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = resolve_connect_proto(ctx),
        .family = 6,
        .is_connect = 1,
    };
    return eval_v6(ctx, policy, &req);
}

SEC("cgroup/sendmsg4")
int op_sendmsg4(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip4, 0, 0, 0 },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = IPPROTO_UDP,
        .family = 4,
        .is_connect = 0,
    };
    return eval_v4(ctx, policy, &req);
}

SEC("cgroup/sendmsg6")
int op_sendmsg6(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip6[0], ctx->user_ip6[1], ctx->user_ip6[2], ctx->user_ip6[3] },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = IPPROTO_UDP,
        .family = 6,
        .is_connect = 0,
    };
    return eval_v6(ctx, policy, &req);
}

SEC("cgroup/recvmsg4")
int op_recvmsg4(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip4, 0, 0, 0 },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = IPPROTO_UDP,
        .family = 4,
        .is_connect = 0,
    };
    /* Kernel BPF_CGROUP_UDP4_RECVMSG verifier requires return value in [1, 1]. */
    (void)eval_v4(ctx, policy, &req);
    return 1;
}

SEC("cgroup/recvmsg6")
int op_recvmsg6(struct bpf_sock_addr *ctx) {
    __u32 uid = (__u32)bpf_get_current_uid_gid();
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy)
        return 1;
    struct eval_req req = {
        .uid = uid,
        .ip = { ctx->user_ip6[0], ctx->user_ip6[1], ctx->user_ip6[2], ctx->user_ip6[3] },
        .port = bpf_ntohs((__u16)ctx->user_port),
        .proto = IPPROTO_UDP,
        .family = 6,
        .is_connect = 0,
    };
    /* Kernel BPF_CGROUP_UDP6_RECVMSG verifier requires return value in [1, 1]. */
    (void)eval_v6(ctx, policy, &req);
    return 1;
}

SEC("cgroup/getpeername4")
int op_getpeername4(struct bpf_sock_addr *ctx) {
    __u64 cookie = bpf_get_socket_cookie(ctx);
    struct orig_dst_val *orig = bpf_map_lookup_elem(&OP_ORIG_DST_MAP, &cookie);
    if (orig && orig->family == 4) {
        ctx->user_ip4 = orig->orig_ip[0];
        ctx->user_port = bpf_htons(orig->orig_port);
    }
    return 1;
}

SEC("cgroup/getpeername6")
int op_getpeername6(struct bpf_sock_addr *ctx) {
    __u64 cookie = bpf_get_socket_cookie(ctx);
    struct orig_dst_val *orig = bpf_map_lookup_elem(&OP_ORIG_DST_MAP, &cookie);
    if (orig) {
        if (orig->family == 4) {
            ctx->user_ip6[0] = 0;
            ctx->user_ip6[1] = 0;
            ctx->user_ip6[2] = bpf_htonl(0x0000ffffU);
            ctx->user_ip6[3] = orig->orig_ip[0];
        } else {
            ctx->user_ip6[0] = orig->orig_ip[0];
            ctx->user_ip6[1] = orig->orig_ip[1];
            ctx->user_ip6[2] = orig->orig_ip[2];
            ctx->user_ip6[3] = orig->orig_ip[3];
        }
        ctx->user_port = bpf_htons(orig->orig_port);
    }
    return 1;
}

SEC("sockops")
int op_sock_ops(struct bpf_sock_ops *skops) {
    __u32 op = skops->op;
    if (op == BPF_SOCK_OPS_TCP_CONNECT_CB || op == BPF_SOCK_OPS_ACTIVE_ESTABLISHED_CB) {
        __u64 cookie = bpf_get_socket_cookie(skops);
        struct orig_dst_val *orig = bpf_map_lookup_elem(&OP_ORIG_DST_MAP, &cookie);
        if (!orig)
            return 1;
        struct peer_tuple_key key = {};
        key.client_port = (__u16)skops->local_port;
        if (skops->family == AF_INET) {
            key.family = 4;
            key.client_ip[0] = skops->local_ip4;
        } else if (skops->family == AF_INET6) {
            key.family = 6;
            key.client_ip[0] = skops->local_ip6[0];
            key.client_ip[1] = skops->local_ip6[1];
            key.client_ip[2] = skops->local_ip6[2];
            key.client_ip[3] = skops->local_ip6[3];
        } else {
            return 1;
        }
        bpf_map_update_elem(&OP_PEER_ORIG_DST, &key, orig, BPF_ANY);
        bpf_sock_ops_cb_flags_set(skops, BPF_SOCK_OPS_STATE_CB_FLAG);
        return 1;
    }
    if (op == BPF_SOCK_OPS_STATE_CB && skops->args[1] == BPF_TCP_CLOSE) {
        __u64 cookie = bpf_get_socket_cookie(skops);
        bpf_map_delete_elem(&OP_ORIG_DST_MAP, &cookie);
    }
    return 1;
}

static __always_inline void emit_skb_audit(
    __u32 uid,
    __u8 family,
    __u8 proto,
    __u8 reason,
    const __u32 dst_ip[4]
) {
    struct audit_event *ev = bpf_ringbuf_reserve(&OP_AUDIT_RINGBUF, sizeof(*ev), 0);
    if (!ev)
        return;
    ev->ts_ns = bpf_ktime_get_ns();
    ev->uid = uid;
    ev->pid = 0;
    ev->family = family;
    ev->proto = proto;
    ev->action = AUDIT_ACTION_DENY;
    ev->reason = reason;
    ev->dst_port = 0;
    ev->_pad = 0;
    ev->dst_ip[0] = dst_ip[0];
    ev->dst_ip[1] = dst_ip[1];
    ev->dst_ip[2] = dst_ip[2];
    ev->dst_ip[3] = dst_ip[3];
    ev->comm[0] = 's'; ev->comm[1] = 'k'; ev->comm[2] = 'b'; ev->comm[3] = '\0';
    bpf_ringbuf_submit(ev, 0);
}

/* Blocks unprivileged ICMP/ICMPv6 ping sockets & any non-TCP/UDP egress packets. */
SEC("cgroup_skb/egress")
int op_cgroup_egress(struct __sk_buff *skb) {
    __u32 uid = bpf_get_socket_uid(skb);
    if (uid == 0)
        return 1;
    struct op_policy_val *policy = bpf_map_lookup_elem(&OP_POLICY_MAP, &uid);
    if (!policy || policy->mode == POLICY_MODE_FULL)
        return 1;

    if (skb->protocol == bpf_htons(ETH_P_IP)) {
        __u8 hdr[20];
        if (bpf_skb_load_bytes(skb, 0, hdr, sizeof(hdr)) < 0)
            return 1;
        __u8 proto = hdr[9];
        __u32 dst_ip4 = 0;
        __builtin_memcpy(&dst_ip4, &hdr[16], sizeof(dst_ip4));
        if (proto == IPPROTO_TCP || proto == IPPROTO_UDP) {
            if (policy->mode == POLICY_MODE_DENY_ALL) {
                if ((policy->flags & FLAG_ALLOW_LOOPBACK) && is_loopback_v4(dst_ip4))
                    return 1;
                __u32 ip[4] = { dst_ip4, 0, 0, 0 };
                emit_skb_audit(uid, 4, proto, AUDIT_REASON_DENY_ALL, ip);
                return 0;
            }
            return 1;
        }
        if (policy->mode == POLICY_MODE_DENY_ALL && (policy->flags & FLAG_ALLOW_LOOPBACK) && is_loopback_v4(dst_ip4))
            return 1;
        __u32 ip[4] = { dst_ip4, 0, 0, 0 };
        __u8 reason = (policy->mode == POLICY_MODE_DENY_ALL) ? AUDIT_REASON_DENY_ALL : AUDIT_REASON_UNSUPPORTED_PROTO;
        emit_skb_audit(uid, 4, proto, reason, ip);
        return 0;
    }

    if (skb->protocol == bpf_htons(ETH_P_IPV6)) {
        __u8 hdr6[40];
        if (bpf_skb_load_bytes(skb, 0, hdr6, sizeof(hdr6)) < 0)
            return 1;
        __u8 proto = hdr6[6];
        __u32 dst_ip6[4];
        __builtin_memcpy(dst_ip6, &hdr6[24], sizeof(dst_ip6));
        if (proto == IPPROTO_TCP || proto == IPPROTO_UDP) {
            if (policy->mode == POLICY_MODE_DENY_ALL) {
                int lo = is_ipv4_mapped_v6(dst_ip6) ? is_loopback_v4(dst_ip6[3]) : is_loopback_v6(dst_ip6);
                if ((policy->flags & FLAG_ALLOW_LOOPBACK) && lo)
                    return 1;
                emit_skb_audit(uid, 6, proto, AUDIT_REASON_DENY_ALL, dst_ip6);
                return 0;
            }
            return 1;
        }
        int lo = is_ipv4_mapped_v6(dst_ip6) ? is_loopback_v4(dst_ip6[3]) : is_loopback_v6(dst_ip6);
        if (policy->mode == POLICY_MODE_DENY_ALL && (policy->flags & FLAG_ALLOW_LOOPBACK) && lo)
            return 1;
        __u8 reason = (policy->mode == POLICY_MODE_DENY_ALL) ? AUDIT_REASON_DENY_ALL : AUDIT_REASON_UNSUPPORTED_PROTO;
        emit_skb_audit(uid, 6, proto, reason, dst_ip6);
        return 0;
    }

    return 1;
}

char _license[] SEC("license") = "Dual MIT/GPL";
