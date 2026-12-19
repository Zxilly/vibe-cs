import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Sparkles } from 'lucide-react';
import { useState } from 'react';

import { Button, Input, Surface } from '../../design/primitives';
import { useAgentStore } from './agentStore';

export function HomeAgentCreatorCard() {
  const openAgentDrawer = useAgentStore((state) => state.openAgentDrawer);
  const [prompt, setPrompt] = useState('');

  const quickStarters = [
    t`挑最近一场比赛自动剪成高光作品`,
    t`总结最近比赛的关键回合与战术得失`,
    t`检查未分析的 Demo 并开始解析`,
  ];

  const handleLaunch = (text: string) => {
    const trimmed = text.trim();
    if (trimmed === '') {
      openAgentDrawer();
      return;
    }
    setPrompt('');
    openAgentDrawer(trimmed);
  };

  return (
    <Surface
      asChild
      tone="subtle"
      padding="md"
    >
      <section
        data-home-agent-creator
        aria-label={t`Agent 一句话创作`}
        className="flex flex-none flex-col gap-3 rounded-lg border border-divider"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span className="flex size-7 flex-none items-center justify-center rounded-md bg-accent-100 text-accent-700">
              <Sparkles className="size-4" aria-hidden="true" />
            </span>
            <div className="min-w-0">
              <h2 className="text-base font-semibold text-text">
                <Trans>一句话让 Agent 开始创作</Trans>
              </h2>
              <p className="text-xs text-neutral-600">
                <Trans>自动挑高光、排镜头、卡音乐节拍或复盘对局，所有修改都可在时间线上随时撤销与微调。</Trans>
              </p>
            </div>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => openAgentDrawer()}
          >
            <Trans>打开对话历史</Trans>
          </Button>
        </div>

        <form
          className="flex flex-wrap items-center gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            handleLaunch(prompt);
          }}
        >
          <Input
            size="md"
            className="min-w-0 flex-1 bg-bg"
            aria-label={t`告诉 Agent 你想创作什么`}
            value={prompt}
            placeholder={t`例如：把最近一场 Mirage 的多杀和残局剪成 45 秒快节奏集锦…`}
            onChange={(event) => setPrompt(event.currentTarget.value)}
          />
          <Button
            type="submit"
            variant="primary"
            size="md"
            className="gap-1.5"
          >
            <Sparkles className="size-4" aria-hidden="true" />
            <Trans>让 Agent 执行</Trans>
          </Button>
        </form>

        <div className="flex flex-wrap items-center gap-1.5">
          {quickStarters.map((starter) => (
            <Button
              key={starter}
              type="button"
              size="xs"
              variant="secondary"
              className="border-divider bg-bg font-normal text-neutral-700 hover:not-disabled:border-neutral-400 hover:not-disabled:text-text"
              onClick={() => handleLaunch(starter)}
            >
              {starter}
            </Button>
          ))}
        </div>
      </section>
    </Surface>
  );
}
