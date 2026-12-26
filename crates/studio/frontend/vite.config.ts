import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// The dev server forwards only to a loopback port. Production is served by Axum.
const port = process.env.STUDIO_PORT
if (port && !/^\d{1,5}$/.test(port)) throw Error('Invalid STUDIO_PORT')
const target = 'http://127.0.0.1:' + port

export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    cors: false,
    proxy: port
      ? {
          '/api': {
            target,
            changeOrigin: true,
            configure(proxy) {
              proxy.on('proxyReq', (out, req) => {
                if (req.headers.origin === 'http://' + req.headers.host) out.setHeader('origin', target)
              })
            },
          },
        }
      : undefined,
  },
  build: {
    outDir: '../web',
    emptyOutDir: true,
    cssCodeSplit: false,
    license: { fileName: 'licenses.txt' },
    rolldownOptions: {
      output: { entryFileNames: 'app.js', assetFileNames: 'app.[ext]' },
    },
  },
})
