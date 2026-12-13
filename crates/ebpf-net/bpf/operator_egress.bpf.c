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

char _license[] SEC("license") = "Dual MIT/GPL";
