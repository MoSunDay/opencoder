# project-create JSON 载荷与 CLI 命令模板

以下示例统一使用占位地址 `http://127.0.0.1:8091` 与 `--no-auth`；若服务端启用鉴权，请替换为 `--token-file /path/to/token` 或设置环境变量 `OPENCODER_SERVER_TOKEN`。

## 1. 创建项目（Goal）

`/tmp/goal.json`：
```json
{
  "title": "示例项目 · 一句话核心目标",
  "detail_md": "# 示例项目\n\n## 目标定位\n...\n\n## 架构方案\n...\n\n## 阶段路线图\n- 01 · ...\n- 02 · ...",
  "sort": 100
}
```

```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project goals create --json @/tmp/goal.json
```

## 2. 创建子项（Initiative）

`/tmp/initiative-01.json`：
```json
{
  "goal_id": "pg-XXXXXXXXXXXXXXXXXXXXXXXXXX",
  "title": "01 · 核心数据模型与接口契约",
  "detail_md": "定义核心领域模型、存储表结构与控制面 REST API，并补齐单元测试。",
  "sort": 10
}
```

```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project initiatives create --json @/tmp/initiative-01.json
```

## 3. 创建 TODO 并设定看板状态

`/tmp/todo-01-1.json`：
```json
{
  "initiative_id": "pi-XXXXXXXXXXXXXXXXXXXXXXXXXX",
  "title": "01-1 · 定义核心协议结构体与序列化校验",
  "draft": "## 目标\n...\n\n## 实施方案\n1. ...\n2. ...\n\n## 验收标准\n- 单元测试全部通过\n- 静态检查零警告"
}
```

```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project todos create --json @/tmp/todo-01-1.json

opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project todos patch pt-XXXXXXXXXXXXXXXXXXXXXXXXXX --json '{"board_status":"todo"}'
```

## 4. 看板列排序与标签（可选）

调整子项某列内的任务顺序（`ids` 为该列全部 TODO ID 的目标顺序）：

`/tmp/reorder.json`：
```json
{
  "initiative_id": "pi-XXXXXXXXXXXXXXXXXXXXXXXXXX",
  "board_status": "todo",
  "ids": [
    "pt-00000000000000000000000001",
    "pt-00000000000000000000000002"
  ]
}
```

```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project todos reorder --json @/tmp/reorder.json
```

查询或创建作用域标签（`global` / `project` / `initiative`）：
```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project tags list --scope-type project --scope-id pg-XXXXXXXXXXXXXXXXXXXXXXXXXX

opencoder-cli --server http://127.0.0.1:8091 --no-auth \
  project tags create --json '{"scope_type":"project","scope_id":"pg-XXXXXXXXXXXXXXXXXXXXXXXXXX","name":"P0"}'
```

## 5. 回读核验

```sh
opencoder-cli --server http://127.0.0.1:8091 --no-auth project goals get pg-XXXXXXXXXXXXXXXXXXXXXXXXXX
opencoder-cli --server http://127.0.0.1:8091 --no-auth project initiatives list --goal pg-XXXXXXXXXXXXXXXXXXXXXXXXXX
opencoder-cli --server http://127.0.0.1:8091 --no-auth project todos list --initiative pi-XXXXXXXXXXXXXXXXXXXXXXXXXX
```
