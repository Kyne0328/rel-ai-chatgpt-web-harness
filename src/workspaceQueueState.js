// Stock/unselected admission. Installed packaging replaces this entire module
// in the selected role, rather than including a runtime fallback.
export function createWorkspaceQueueState() {
  const lanes = new Map();
  const trim = (key, lane) => {
    if (!lane.waiting.length && !lane.held.size) lanes.delete(key);
  };
  return {
    enqueue(key, ticket, writer, deadline) {
      let lane = lanes.get(key);
      if (!lane) {
        lane = { waiting: [], held: new Map(), writer: 0 };
        lanes.set(key, lane);
      }
      lane.waiting.push({ ticket, writer, deadline });
      return true;
    },
    remove(key, ticket) {
      const lane = lanes.get(key);
      const index = lane?.waiting.findIndex(entry => entry.ticket === ticket) ?? -1;
      if (index < 0) return false;
      lane.waiting.splice(index, 1);
      trim(key, lane);
      return true;
    },
    advance(key, now) {
      const lane = lanes.get(key);
      const head = lane?.waiting[0];
      if (!head) return 0;
      if (head.deadline > 0 && now >= head.deadline) {
        lane.waiting.shift();
        trim(key, lane);
        return -head.ticket;
      }
      if (lane.writer || (head.writer && lane.held.size)) return 0;
      lane.waiting.shift();
      lane.held.set(head.ticket, head.writer);
      if (head.writer) lane.writer = head.ticket;
      return head.ticket;
    },
    release(key, ticket) {
      const lane = lanes.get(key);
      if (!lane?.held.has(ticket)) return false;
      if (lane.held.get(ticket)) lane.writer = 0;
      lane.held.delete(ticket);
      trim(key, lane);
      return true;
    },
    pending: key => lanes.get(key)?.waiting.length ?? 0,
    waiting: (key, index) => lanes.get(key)?.waiting[index]?.ticket ?? 0,
    writer: key => lanes.get(key)?.writer ?? 0,
    readers(key) {
      const lane = lanes.get(key);
      return lane && !lane.writer ? lane.held.size : 0;
    }
  };
}
