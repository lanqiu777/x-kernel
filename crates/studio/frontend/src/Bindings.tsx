import { Box, Folder, Lock, SlidersHorizontal } from 'lucide-react'
import type { Binding } from './domain'
import type { Preset } from './providers'

type Props = {
  value: Binding
  change: (binding: Binding) => void
  model: string
  workspaces: string[]
  providers: Preset[]
  setup: boolean
  disabled: boolean
  settings: () => void
}

export function Bindings({
  value,
  change,
  model,
  workspaces,
  providers,
  setup,
  disabled,
  settings,
}: Props) {
  const selected = providers.find((p) => p.id === value.provider)
  return (
    <div className="bindings">
      <label title={selected?.model.model || model}>
        {selected && !selected.ready ? <Lock /> : <Box />}
        <select
          aria-label="会话模型"
          disabled={disabled}
          value={value.provider}
          onChange={(e) => change({ ...value, provider: e.target.value })}
        >
          <option value="default" disabled={setup}>
            {setup ? '请选择模型' : model + ' · 启动配置'}
          </option>
          {providers.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name} · {p.model.model}
              {p.ready ? '' : ' · 需解锁'}
            </option>
          ))}
        </select>
      </label>
      <label title={value.workspace}>
        <Folder />
        <select
          aria-label="会话工作区"
          disabled={disabled}
          value={value.workspace}
          onChange={(e) => change({ ...value, workspace: e.target.value })}
        >
          {workspaces.map((name) => (
            <option key={name} value={name}>
              {name === 'default' ? '默认工作区' : name}
            </option>
          ))}
        </select>
      </label>
      <button className="icon" type="button" onClick={settings} title="配置模型" aria-label="配置模型">
        <SlidersHorizontal />
      </button>
    </div>
  )
}
