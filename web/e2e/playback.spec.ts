// A download in HEVC plays from its H.264 copy, and downloads as the original.
// Runs after library.spec.ts, which expects only the generated library.
import { expect, test } from '@playwright/test';

type Item = { id: number; filename: string };

test('an HEVC download plays from its H.264 copy', async ({ page }) => {
  const started = await page.request.post('/api/import', { data: { urls: ['https://example.com/dance'] } });
  expect(started.ok()).toBe(true);

  let id = 0;
  await expect
    .poll(
      async () => {
        const { media } = (await (await page.request.get('/api/media?limit=50')).json()) as { media: Item[] };
        id = media.find((m) => m.filename === 'dance.mp4')?.id ?? 0;
        return id && (await (await page.request.get(`/api/media/${id}`)).json()).playUrl;
      },
      { timeout: 30_000 },
    )
    .toMatch(/^\/p\/\d+$/);

  await page.goto(`/m/${id}`);
  const video = page.locator('video');
  await expect(video).toHaveAttribute('src', `/p/${id}`);
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.videoWidth)).toBe(320);
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0);
  await page.getByRole('button', { name: 'Edit', exact: true }).click();
  await expect(page.getByRole('link', { name: 'Download', exact: true })).toHaveAttribute('href', `/f/${id}`);
});
