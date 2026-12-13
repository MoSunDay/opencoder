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

char _license[] SEC("license") = "Dual MIT/GPL";
