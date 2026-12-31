import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { deviceSync, HANDOFF_TOPIC_PREFIX } from './deviceSync';

const connect = vi.hoisted(() => vi.fn());
vi.mock('mqtt', () => ({ default: { connect } }));

const client = {
  connected: false,
  on: vi.fn(), end: vi.fn(), publish: vi.fn(), subscribe: vi.fn(),
  unsubscribe: vi.fn(), removeListener: vi.fn(),
};
const payload = { video_id: 'abcdefghijk', title: 'Song', position_secs: 5, sent_at: 1 };

describe('handoff while connecting', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    client.connected = false;
    connect.mockReturnValue(client);
    deviceSync.setHandoffScope('account-1');
  });
  afterEach(() => { deviceSync.setHandoffScope(null); });

  async function finishConnecting() {
    await vi.waitFor(() => expect(connect).toHaveBeenCalledOnce());
    client.connected = true;
    client.on.mock.calls.find(([event]) => event === 'connect')![1]();
  }

  it('shares the connection and cancels a send if the account changed', async () => {
    const stop = deviceSync.listenForHandoff(vi.fn());
    const send = deviceSync.sendHandoff(payload);
    deviceSync.setHandoffScope('account-2');
    await finishConnecting();
    await expect(send).rejects.toThrow('Akun berubah');
    expect(client.publish).not.toHaveBeenCalled();
    expect(client.subscribe).toHaveBeenCalledOnce();
    expect(client.subscribe).toHaveBeenCalledWith(HANDOFF_TOPIC_PREFIX + '/account-2', { qos: 1 });
    stop();
    expect(client.unsubscribe).toHaveBeenCalledOnce();
  });

  it('does not revive a listener removed before the connection finishes', async () => {
    const stop = deviceSync.listenForHandoff(vi.fn());
    stop();
    await finishConnecting();
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(client.subscribe).not.toHaveBeenCalled();
  });
});
