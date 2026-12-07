import type * as FlexLayout from 'flexlayout-react';

export async function createFlexLayoutMock(
  importOriginal: <T = unknown>() => Promise<T>,
): Promise<Record<string, unknown>> {
  const actual = await importOriginal<typeof FlexLayout>();
  const React = await import('react');
  const panelIds = [
    'project-panel',
    'program-panel',
    'source-panel',
    'tactical-panel',
    'timeline-panel',
    'inspector-panel',
    'agent-panel',
    'mixer-panel',
  ];
  return {
    ...actual,
    Layout: ({ model, factory, onRenderTab, onAction }: React.ComponentProps<typeof actual.Layout>) => React.createElement(
      'div',
      { className: 'flexlayout__layout', 'data-testid': 'flexlayout-test-host' },
      panelIds.map((id) => {
        const node = model.getNodeById(id) as FlexLayout.TabNode;
        if (node === undefined) return null;
        const values = { content: node.getName() } as FlexLayout.ITabRenderValues;
        onRenderTab?.(node, values);
        let parent = node.getParent();
        while (parent !== undefined && !(parent instanceof actual.TabSetNode) && !(parent instanceof actual.BorderNode)) parent = parent.getParent();
        const open = parent instanceof actual.TabSetNode || (parent instanceof actual.BorderNode && parent.isShowing());
        const applyAction = (action: FlexLayout.Action) => {
          const accepted = onAction === undefined ? action : onAction(action);
          if (accepted !== undefined) model.doAction(accepted);
        };
        return React.createElement(
          'section',
          { key: id },
          open ? React.createElement('button', { role: 'tab', 'aria-selected': node.isSelected(), onClick: () => applyAction(actual.Actions.selectTab(id)) }, values.content) : null,
          open ? React.createElement('button', { 'aria-label': `隐藏面板 ${node.getName()}`, onClick: () => applyAction(actual.Actions.deleteTab(id)) }, '×') : null,
          // Domain scenarios render open monitor peers together; source visibility
          // still follows its actual selected tab so playback can pause on hiding.
          React.createElement('div', { hidden: !open || (id === 'source-panel' && !node.isSelected()) }, factory(node)),
        );
      }),
    ),
  };
}
