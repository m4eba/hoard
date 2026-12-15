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

test('a copy that becomes ready while watching keeps the position', async ({ page }) => {
  const { media } = (await (await page.request.get('/api/media?limit=50')).json()) as { media: Item[] };
  const id = media.find((m) => m.filename === 'red.mp4')!.id;
  // Stands in for a conversion finishing: the details name another URL.
  let ready = false;
  await page.route(`**/api/media/${id}`, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    await route.fulfill({ response, json: { ...body, playUrl: ready ? `/p/${id}` : `/f/${id}` } });
  });

  await page.goto(`/m/${id}`);
  const video = page.locator('video');
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.currentTime)).toBeGreaterThan(0);
  await video.evaluate((v: HTMLVideoElement) => {
    v.pause();
    v.currentTime = 1.5;
  });

  ready = true;
  // Any event about this video refetches its details.
  await page.request.post(`/api/media/${id}/storyboard`);
  await expect(video).toHaveAttribute('src', `/p/${id}`, { timeout: 15_000 });
  await expect.poll(() => video.evaluate((v: HTMLVideoElement) => v.readyState)).toBeGreaterThanOrEqual(2);
  await page.waitForTimeout(500);
  expect(await video.evaluate((v: HTMLVideoElement) => [v.currentTime, v.paused])).toEqual([1.5, true]);
});
