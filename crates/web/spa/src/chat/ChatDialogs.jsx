import { memo } from 'react';
import { Button, Input, Select, Space } from 'antd';
import { ResponsiveSheet } from '../ui/responsiveSheet.jsx';
import { EditButton } from '../ui/permissions.jsx';
import { ModelModal } from '../modelModal.jsx';
import { QuestionModal } from '../questionModal.jsx';
import { ConfigEnvDrawer } from './configEnvDrawer.jsx';
import { SubtasksDrawer } from './subtasksDrawer.jsx';
import { BgDrawer } from './bgDrawer.jsx';
import { ExtensionsDrawer } from './extensionsDrawer.jsx';
import { PlanReviewDrawer } from './planReviewDrawer.jsx';
import { PromoteTodoSheet } from './promoteTodoSheet.jsx';

// The chat console's modal layer, moved out of chat.jsx verbatim: the model
// picker, the Operator launch configuration, the annotation input and the
// question modal. Presentational only — every piece of state stays owned by
// ChatPanel, passed through props.
export const ChatDialogs = memo(function ChatDialogs({
  modelOpen, sessionId, nodeId, onCloseModel, onModelPicked, notice,
  launchOpen, onCloseLaunch, onOkLaunch,
  operatorHarness, setOperatorHarness, operatorEnvs, setOperatorEnvs,
  annoOpen, onCloseAnno, annoText, setAnnoText, onSaveAnnotation,
  configDrawerTab, onCloseConfigDrawer, configBusy,
  subtasksOpen, onCloseSubtasks, bgOpen, onCloseBg, liveTurns, onAppendSubtaskSummary,
  extDrawerTab, onCloseExtDrawer, onInsertSkill,
  reviewOpen, onCloseReview, sessionAgent, liveSubagents, workspaceFiles, onInsertPath, onConfirmPlanClear,
  promoteTodoOpen, onClosePromoteTodo, modeKind, draftText,
  questionSessionId, questionActive, questionRefreshSignal, onQuestionChange,
}) {
  return (
    <>
      {modelOpen ? <ModelModal open sessionId={sessionId} nodeId={nodeId} onClose={onCloseModel} onPicked={onModelPicked} onNotice={notice} /> : null}

      <ResponsiveSheet
        title="Operator 启动配置"
        open={launchOpen}
        onClose={onCloseLaunch}
        footer={(
          <Space style={{ width: '100%', justifyContent: 'flex-end' }}>
            <Button onClick={onCloseLaunch}>取消</Button>
            <Button type="primary" onClick={onOkLaunch}>确定</Button>
          </Space>
        )}
      >
        <Space orientation="vertical" style={{ width: '100%' }}>
          <Select aria-label="Operator Harness" value={operatorHarness} options={[{ value: 'opencoder', label: 'OpenCoder' }, { value: 'codex', label: 'Codex' }]} onChange={setOperatorHarness} popupMatchSelectWidth={180} style={{ width: '100%' }} />
          <Input.TextArea aria-label="Operator 环境变量" value={operatorEnvs} onChange={(e) => setOperatorEnvs(e.target.value)} rows={5} placeholder="每行一个 KEY=VALUE；仅在创建会话时注入" autoComplete="off" spellCheck={false} />
        </Space>
      </ResponsiveSheet>

      <ResponsiveSheet
        title="设置批注"
        open={annoOpen}
        footer={null}
        onClose={onCloseAnno}
      >
        <Input
          value={annoText}
          placeholder="批注内容（留空保存即清除）"
          onChange={(e) => setAnnoText(e.target.value)}
          onPressEnter={() => onSaveAnnotation(annoText.trim())}
        />
        <Space style={{ marginTop: 12 }}>
          <EditButton type="primary" onClick={() => onSaveAnnotation(annoText.trim())}>保存</EditButton>
          <Button onClick={() => setAnnoText('')}>清除</Button>
        </Space>
      </ResponsiveSheet>

      {configDrawerTab ? (
        <ConfigEnvDrawer
          open
          initialTab={configDrawerTab || 'config'}
          nodeId={nodeId}
          busy={Boolean(configBusy)}
          onClose={onCloseConfigDrawer}
          onNotice={notice}
        />
      ) : null}

      {subtasksOpen ? (
        <SubtasksDrawer
          open
          sessionId={sessionId}
          liveTurns={liveTurns}
          onClose={onCloseSubtasks}
          onNotice={notice}
          onAppendSummary={onAppendSubtaskSummary}
        />
      ) : null}

      {bgOpen ? (
        <BgDrawer
          open
          sessionId={sessionId}
          liveTurns={liveTurns}
          onClose={onCloseBg}
          onNotice={notice}
        />
      ) : null}

      {extDrawerTab ? (
        <ExtensionsDrawer
          open
          initialTab={extDrawerTab || 'skill'}
          nodeId={nodeId}
          onClose={onCloseExtDrawer}
          onNotice={notice}
          onInsertSkill={onInsertSkill}
        />
      ) : null}

      {reviewOpen ? (
        <PlanReviewDrawer
          open
          nodeId={nodeId}
          sessionId={sessionId}
          sessionAgent={sessionAgent}
          busy={Boolean(configBusy)}
          liveSubagents={liveSubagents}
          turns={liveTurns}
          workspaceFiles={workspaceFiles}
          onClose={onCloseReview}
          onInsertPath={onInsertPath}
          onConfirmPlanClear={onConfirmPlanClear}
        />
      ) : null}

      {promoteTodoOpen ? (
        <PromoteTodoSheet
          open
          nodeId={nodeId}
          modeKind={modeKind}
          sessionAgent={sessionAgent}
          draftText={draftText}
          turns={liveTurns}
          onClose={onClosePromoteTodo}
          onNotice={notice}
        />
      ) : null}

      <QuestionModal sessionId={questionSessionId} active={questionActive} refreshSignal={questionRefreshSignal} onQuestionChange={onQuestionChange} />
    </>
  );
});
