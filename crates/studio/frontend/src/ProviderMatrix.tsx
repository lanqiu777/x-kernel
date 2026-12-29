import { useState } from 'react'
import { Activity } from 'lucide-react'
import { declared, evidence, labels, reasons, suggestions, type Report } from './capabilities'
import type { Preset, Spec } from './providers'
import './matrix.css'

type Props = {
  spec: Spec
  id: string
  entries: Preset[]
  reports: Record<string, Report>
  disabled: boolean
  running: boolean
  run: () => void
  cancel: () => void
  apply: (report: Report) => void
}

export function ProviderMatrix({
  spec,
  id,
  entries,
  reports,
  disabled,
  running,
  run,
  cancel,
  apply,
}: Props) {
  const [peer, compare] = useState('')
  const report = reports[id]
  const peers = entries.filter((p) => p.id !== id && reports[p.id])
  const other = peer ? reports[peer] : undefined
  const changes = report ? suggestions(spec, report) : []
  return (
    <details className="provider-matrix">
      <summary>模型兼容性矩阵</summary>
      <div className="between">
        <small>
          向当前地址发送最多 8
          次固定测试请求，可能计费。开启推理时会测试公开摘要。不会执行工具或上传会话。
        </small>
        {running ? (
          <button onClick={cancel}>停止探测</button>
        ) : (
          <button disabled={disabled} onClick={run}>
            <Activity />
            探测能力
          </button>
        )}
      </div>
      {running && (
        <small role="status">正在逐项探测，最长 60 秒。停止后已发出的请求仍可能产生费用。</small>
      )}
      {report && (
        <>
          <small role="status">
            共 {report.requests} 次请求 · 每次最多 {report.max_tokens} 个输出 token ·
            结果仅保留到关闭设置
          </small>
          {!!peers.length && (
            <label>
              对照配置
              <select value={peer} onChange={(e) => compare(e.target.value)}>
                <option value="">不对照</option>
                {peers.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name} · {p.model.model}
                  </option>
                ))}
              </select>
            </label>
          )}
          <div className="matrix-scroll">
            <table aria-label="模型能力实测">
              <thead>
                <tr>
                  <th>能力</th>
                  <th>声明</th>
                  <th>本次实测</th>
                  {other && <th>对照实测</th>}
                </tr>
              </thead>
              <tbody>
                {report.checks.map((check) => {
                  const alt = other?.checks.find((c) => c.feature === check.feature)
                  return (
                    <tr key={check.feature}>
                      <th scope="row">{labels[check.feature]}</th>
                      <td>{declared(spec, check.feature)}</td>
                      <td>
                        <strong data-state={check.evidence}>{evidence[check.evidence]}</strong>
                        {check.latency_ms != null && <small> · {check.latency_ms} ms</small>}
                        <div>{reasons[check.reason]}</div>
                      </td>
                      {other && (
                        <td>
                          {alt && (
                            <strong data-state={alt.evidence} title={reasons[alt.reason]}>
                              {evidence[alt.evidence]}
                            </strong>
                          )}
                        </td>
                      )}
                    </tr>
                  )
                })}
              </tbody>
            </table>
          </div>
          {changes.length > 0 && (
            <div className="between">
              <small>可开启{changes.map((f) => labels[f]).join('、')}。保存后仅用于新会话。</small>
              <button disabled={disabled} onClick={() => apply(report)}>
                {id ? '复制并应用' : '应用到草稿'}
              </button>
            </div>
          )}
          <small>一次探测只反映本次请求。没有返回工具调用或摘要，也可能是模型自行选择的结果。</small>
        </>
      )}
    </details>
  )
}
