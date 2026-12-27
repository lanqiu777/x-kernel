import { useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import {
  Check,
  CircleAlert,
  Copy,
  KeyRound,
  Lock,
  Plus,
  Radio,
  SlidersHorizontal,
  X,
} from 'lucide-react'
import { request, useCatalog } from './api'
import { duplicate, normalize, protocolNames, template } from './providers'
import { ProviderFields } from './ProviderFields'

type Props = { initial: string; close: () => void; select: (id: string) => void }
type Action = 'test' | 'save' | 'unlock' | 'lock'

export function Providers({ initial, close, select }: Props) {
  const catalog = useCatalog()
  const client = useQueryClient()
  const entries = catalog.data?.providers ?? []
  const [id, pick] = useState(initial === 'default' ? '' : initial)
  const [draft, edit] = useState(() => template('deepseek'))
  const [pending, setPending] = useState<Action | null>(null)
  const [feedback, notify] = useState<{ text: string; error?: boolean } | null>(null)
  const secret = useRef<HTMLInputElement>(null)
  const entry = entries.find((p) => p.id === id)
  const locked = Boolean(entry)
  const spec = entry ?? draft
  const busy = !!pending
  function reset() {
    if (secret.current) secret.current.value = ''
    notify(null)
  }
  function open(id: string, data = template('deepseek')) {
    reset()
    pick(id)
    edit(data)
  }

  // Keep secrets out of component state, TanStack's mutation cache and storage.
  async function perform(action: Action) {
    if (busy) return
    const key = secret.current?.value.trim() || ''
    setPending(action)
    notify(null)
    try {
      if (action === 'unlock' && !key) throw Error('请先输入 API Key。')
      const path = 'providers/' + encodeURIComponent(id)
      if (action === 'test') {
        const result = await request<{ latency_ms: number }>(
          entry ? path + '/test' : 'providers/test',
          undefined,
          entry ? {} : { ...normalize(draft), key },
        )
        notify({ text: '连接成功 · ' + result.latency_ms + ' ms' })
        return
      }
      const result =
        action === 'save'
          ? await request<{ id: string }>('providers', undefined, { ...normalize(draft), key })
          : await request<{ id: string }>(path + '/key', undefined, {
              key: action === 'lock' ? '' : key,
            })
      reset()
      await client.invalidateQueries({ queryKey: ['providers'] })
      pick(result.id)
      if (action !== 'lock') select(result.id)
      notify({ text: action === 'lock' ? '已从服务中移除密钥。' : '已保存，新会话将使用此配置。' })
    } catch (e) {
      notify({
        error: true,
        text: e instanceof Error && !(e instanceof TypeError) ? e.message : '无法访问本地服务。',
      })
    } finally {
      setPending(null)
    }
  }
  return (
    <section className="preferences">
      <header className="between">
        <strong>
          <SlidersHorizontal />
          模型设置
        </strong>
        <button aria-label="关闭模型设置" className="icon" onClick={close}>
          <X />
        </button>
      </header>
      <div className="settings-body">
        <nav aria-label="模型配置列表">
          <button disabled={busy} aria-current={!id} onClick={() => open('')}>
            <Plus />
            新增配置
          </button>
          {entries.map((p) => (
            <button key={p.id} disabled={busy} aria-current={id === p.id} onClick={() => open(p.id)}>
              {p.ready ? <i className="dot running" /> : <Lock />}
              <span>
                {p.name}
                <small>
                  {protocolNames[p.model.protocol]} · {p.model.model}
                </small>
              </span>
            </button>
          ))}
        </nav>
        <div className="settings-panel">
          {catalog.isError && (
            <p role="alert" className="warning">
              {catalog.error.message} <button onClick={() => void catalog.refetch()}>重试</button>
            </p>
          )}
          {id && !entry ? (
            <p>{catalog.isLoading ? '正在读取配置…' : '未找到配置，请重新选择。'}</p>
          ) : (
            <>
              <div className="settings-fields" key={id}>
                <div className="between">
                  <strong>{entry ? '配置详情' : '添加模型'}</strong>
                  {entry && (
                    <button disabled={busy} onClick={() => open('', duplicate(entry))}>
                      <Copy />
                      复制为新配置
                    </button>
                  )}
                </div>
                <ProviderFields
                  spec={spec}
                  change={(next, resetKey) => {
                    if (resetKey) reset()
                    notify(null)
                    edit(next)
                  }}
                  locked={locked || busy}
                />
                {(!entry || entry.requires_key) && (
                  <div className="credentials">
                    <label>
                      <span>
                        <KeyRound />
                        API Key
                      </span>
                      <input
                        type="password"
                        spellCheck={false}
                        ref={secret}
                        disabled={busy}
                        autoComplete="off"
                        onChange={() => notify(null)}
                        placeholder={
                          entry
                            ? entry.ready
                              ? '已配置 · 输入新密钥以替换'
                              : '重启后请重新输入'
                            : '无需认证时可留空'
                        }
                      />
                    </label>
                    <small>
                      Studio
                      仅在进程内存中使用密钥。退出后需重新输入。配置名称、模型和服务地址会保存在本地。
                    </small>
                    {entry && (
                      <div className="credential-actions">
                        {entry.ready && (
                          <button disabled={busy} onClick={() => void perform('lock')}>
                            <Lock />
                            清除密钥
                          </button>
                        )}
                        <button disabled={busy} onClick={() => void perform('unlock')}>
                          {entry.ready ? '更新密钥' : '解锁配置'}
                        </button>
                      </div>
                    )}
                  </div>
                )}
                <small>新会话会沿用启动配置的权限和工具。单独指定的工作模型保持原样。</small>
              </div>
              <footer>
                {feedback && (
                  <div role={feedback.error ? 'alert' : 'status'} className="feedback">
                    {feedback.error ? <CircleAlert /> : <Check />}
                    {feedback.text}
                  </div>
                )}
                <small>测试会发起一次简短请求，可能计费。已保存的配置使用服务内的密钥。</small>
                <div className="between">
                  <button
                    disabled={busy || (entry && !entry.ready)}
                    onClick={() => void perform('test')}
                  >
                    <Radio />
                    {pending === 'test' ? '测试中…' : '测试连接'}
                  </button>
                  {entry ? (
                    <button
                      className="primary"
                      disabled={busy || !entry.ready}
                      onClick={() => {
                        select(id)
                        close()
                      }}
                    >
                      用于新会话
                    </button>
                  ) : (
                    <button
                      className="primary"
                      disabled={
                        busy ||
                        !draft.name.trim() ||
                        !draft.model.model.trim() ||
                        !draft.model.endpoint.trim()
                      }
                      onClick={() => void perform('save')}
                    >
                      保存配置
                    </button>
                  )}
                </div>
              </footer>
            </>
          )}
        </div>
      </div>
    </section>
  )
}
