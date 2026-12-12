import { defineConfig } from '@playwright/test'

const url = process.env.STUDIO_URL
export default defineConfig({
  testDir: 'e2e',
  use: { baseURL: url || 'http://127.0.0.1:5185', viewport: { width: 1440, height: 900 } },
  reporter: 'list',
  workers: 1,
  webServer: url
    ? undefined
    : {
        command: 'npm run preview',
        url: 'http://127.0.0.1:5185',
        reuseExistingServer: false,
      },
})
