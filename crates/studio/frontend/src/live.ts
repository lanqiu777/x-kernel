import { useEffect, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { openStream } from './api'

export type Frame =
  { type: 'append' | 'reset'; text: string; clipped: boolean; summary?: string } | { type: 'end' }

// Each server event contains one JSON data line. Keep incomplete lines across
// reads, including split UTF-8 characters handled by TextDecoderStream.
export class Decoder {
  private rest = ''
  push(chunk: string): Frame[] {
    const lines = (this.rest + chunk).split('\n')
    this.rest = lines.pop()!
    return lines.filter((line) => line.startsWith('data:')).map((line) => JSON.parse(line.slice(5)))
  }
}

export function useLive(id: string, active: boolean) {
  const query = useQueryClient()
  const [preview, set] = useState({ text: '', summary: '', clipped: false, retrying: false })
  useEffect(() => {
    if (!active) return
    let timer: ReturnType<typeof setTimeout> | undefined
    const abort = new AbortController()
    let delay = 500
    async function listen() {
      try {
        const res = await openStream(id, abort.signal)
        if (!res.ok || !res.body) throw Error('disconnected')
        const reader = res.body.pipeThrough(new TextDecoderStream()).getReader()
        let text = ''
        let summary = ''
        const decoder = new Decoder()
        for (;;) {
          const chunk = await reader.read()
          if (abort.signal.aborted) return
          if (chunk.done) break
          for (const event of decoder.push(chunk.value)) {
            if (event.type === 'end') return
            text = event.type === 'reset' ? event.text : text + event.text
            delay = 500
            // Summary frames carry the complete current provider summary.
            summary = event.summary ?? (event.type === 'reset' ? '' : summary)
            set({ text, summary, clipped: event.clipped, retrying: false })
          }
        }
        throw Error('disconnected')
      } catch {
        if (!abort.signal.aborted) {
          set({ text: '', summary: '', clipped: false, retrying: true })
          timer = setTimeout(listen, delay)
          delay = Math.min(8000, delay * 2)
        }
      } finally {
        if (!abort.signal.aborted) {
          void query.invalidateQueries({ queryKey: ['session', id] })
          void query.invalidateQueries({ queryKey: ['tools', id] })
          void query.invalidateQueries({ queryKey: ['mtrace', id] })
          void query.invalidateQueries({ queryKey: ['sessions'] })
        }
      }
    }
    void listen()
    return () => {
      abort.abort()
      clearTimeout(timer)
      set({ text: '', summary: '', clipped: false, retrying: false })
    }
  }, [active, id, query])
  return preview
}
