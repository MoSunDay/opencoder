---
name: project-create
description: 设计并创建 OpenCoder 完整三层项目结构（项目 Goal → 子项 Initiative → 任务 TODO），通过 opencoder-cli project API 规范化落盘、排序与回读验收。
---

# project-create —— OpenCoder 项目 / 子项 / TODO 创建规范

当用户要求在 OpenCoder 项目看板（`/project`）中立项、完成架构拆解并注册「项目 → 子项 → TODO」时，遵循本技能的标准流程与质量基线。

## 1. 铁律与安全红线

- **只走官方 API**：一律通过 `opencoder-cli project` 调用控制面 HTTP API，严禁直接读写 SQLite/Turso 数据库文件。
- **零硬编码凭证**：严禁在技能正文、项目描述、TODO 草稿、临时脚本或终端报告中写入 Token、密码、API Key 或私钥。
- **长正文走 JSON 文件**：包含中文、多行 Markdown、代码块或反引号的请求体，必须写入临时 JSON 文件后通过 `--json @/abs/path.json` 传入，避免 shell 转义破坏内容；调用完成后删除临时文件。
- **只建不越权执行**：创建项目/子项/TODO 本身不自动派发执行；除非用户明确要求立即开始执行，否则不擅自调用 `todos plan` / `todos execute` / `todos dispatch`。

## 2. 连接与鉴权探测

1. 确定服务端地址：优先使用用户提供的 URL（`--server` 支持直接粘贴浏览器 `/project` 等路径，CLI 会自动归一）或环境 `OPENCODER_SERVER_URL` / `~/.config/opencoder/ctl.json`。
2. 探测鉴权开关（只读、无需登录）：
   ```sh
   opencoder-cli --server <SERVER_URL> --no-auth raw call GET /api/auth/status
   ```
   - 若返回 `"enabled": false`：后续命令带 `--no-auth`；
   - 若返回 `"enabled": true`：复用用户已配置的 `--token-file` 或环境变量 `OPENCODER_SERVER_TOKEN`，不擅自签发或轮换 Token。

## 3. 查重与三层结构设计

落盘前必须先拉取现有总览，避免创建同名或语义重叠的重复项目：

```sh
opencoder-cli --server <SERVER_URL> --no-auth project overview
```

若确认需新建项目，先完成完整的三层架构设计，再按顺序写入：

### 3.1 项目（Goal：`project goals create`）
- `title`：简洁明确，建议采用 `<主题名称> · <核心目标一句话>`。
- `detail_md`：结构化设计总纲，应涵盖：
  1. **目标定位**：解决什么问题、面向哪些端/节点与核心价值；
  2. **现有基座盘点**：若基于现有代码库，列出已验证的真实模块路径与契约；
  3. **架构设计与边界约束**：核心数据模型、安全/权限边界、兼容策略；
  4. **阶段路线图**：各子项拆分与里程碑验收口径。
- `sort`：可选排序权重（数字越小越靠前，未指定时可取合理递增序号）。

### 3.2 子项（Initiative：`project initiatives create`）
- 按高内聚模块或交付阶段划分为 **3–8 个子项**，推荐标题编号 `01 · <模块/阶段名>`、`02 · ...`。
- 必传 `goal_id`（上一步返回的 `pg-...`），推荐 `sort` 使用 `10, 20, 30...` 间隔以便后续插项。
- `detail_md` 写清该子项的职责边界、输入输出契约与完成定义。

### 3.3 任务（TODO：`project todos create`）
- 每个 TODO 必须是**独立可交付、边界清晰、可验证**的最小闭环单元，标题推荐 `<子项编号>-<序号> · <动作与产物>`（如 `01-1 · 定义核心协议模型`）。
- 必传 `initiative_id`（对应 `pi-...`）、`title` 与结构化 `draft`：
  - `## 目标`：明确本任务要解决的单点问题；
  - `## 实施方案`：具体到模块/文件边界、接口签名、边界条件与错误处理；
  - `## 验收标准`：可执行的测试命令、正向与负面验证用例、门禁要求；
  - `## 依赖关系`（可选）：标明前置 TODO 或外部前提。
- 看板状态：`todos create` 后按需用 `project todos patch <TODO_ID>` 设定 `board_status`（合法值：`backlog`、`todo`、`in_progress`、`done`；新建待排期任务通常设为 `todo` 或 `backlog`）。

## 4. 创建顺序与防重重试

严格按父子依赖顺序落盘（详细命令与 JSON 字段模板见 [references/payload-templates.md](references/payload-templates.md)）：

1. 创建项目 `project goals create --json @/tmp/goal.json` → 记录 `goal_id`（`pg-...`）；
2. 逐个创建子项 `project initiatives create --json @/tmp/init-N.json` → 记录各 `initiative_id`（`pi-...`）；
3. 逐个创建 TODO `project todos create --json @/tmp/todo-N-M.json` → 记录各 `todo_id`（`pt-...`），按需 `patch` 看板列、负责人/关注人（先查 `project people`）与标签（先查/建 `project tags`）；
4. 如需调整某子项内列排序，调用 `project todos reorder --json @/tmp/reorder.json`。

若任意单次创建请求超时或报错，先用 `project overview` / `list` 查重确认是否已写入，再决定是否补建，严禁盲目重放造成重复条目。

## 5. 回读验收与结果汇报

全部落盘后，必须执行回读校验确认落库完整：

```sh
opencoder-cli --server <SERVER_URL> --no-auth project goals get <GOAL_ID>
opencoder-cli --server <SERVER_URL> --no-auth project initiatives list --goal <GOAL_ID>
opencoder-cli --server <SERVER_URL> --no-auth project overview
```

核对以下四项全部无误后再向用户交付：
- 项目、子项、TODO 数量与预期一致；
- 每个子项的 `goal_id` 与每个 TODO 的 `initiative_id` 归属正确；
- `detail_md` 与 `draft` Markdown 正文未因转义截断或乱码；
- 最终回复清晰列出：**项目 ID 与访问地址、全部子项 ID 与名称、每个子项下全部 TODO 的 ID/标题/看板状态**。
