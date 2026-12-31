"""Wave function collapse on any graph.

Each slot starts as every tile at once. The slot with the least choice left is given one of its
tiles at random, by weight; tiles its neighbours can no longer stand beside are struck out, and
those struck out beside them, until nothing changes. A slot left with nothing undoes the last
choice, which is struck out instead.
"""
import numpy as np


def collapse(weights, links, rng):
    """weights: for each slot, a weight for each tile (0: never). links: (i, j, ok), where ok[a, b]
    says tile a at slot i may stand beside b at slot j. Returns a tile for each slot, or None if
    nothing fits."""
    weights = [np.asarray(w, float) for w in weights]
    beside = [[] for _ in weights]
    for i, j, ok in links:
        ok = np.asarray(ok, bool); beside[i].append((j, ok)); beside[j].append((i, ok.T))

    def settle(left, queue):
        while queue:
            i = queue.pop()
            for j, ok in beside[i]:
                keep = left[j] & ok[left[i]].any(0)
                if not keep.any(): return False
                if (keep != left[j]).any(): left[j] = keep; queue.append(j)
        return True

    def spread(p): p = p / p.sum(); return -float((p * np.log(p)).sum())

    left = [w > 0 for w in weights]
    if not all(m.any() for m in left) or not settle(left, list(range(len(left)))): return None
    undo = []
    while True:
        open_ = [i for i, m in enumerate(left) if m.sum() > 1]
        if not open_: return [int(np.argmax(m)) for m in left]
        i = min(open_, key=lambda i: spread(weights[i][left[i]]) + 1e-6 * rng.random())
        at = np.flatnonzero(left[i]); p = weights[i][at]; tile = int(rng.choice(at, p=p / p.sum()))
        undo.append((list(left), i, tile)); left = list(left); left[i] = np.arange(len(left[i])) == tile
        ok = settle(left, [i])
        while not ok:
            if not undo: return None
            left, i, tile = undo.pop(); left[i] = left[i] & (np.arange(len(left[i])) != tile)
            ok = bool(left[i].any()) and settle(left, [i])
