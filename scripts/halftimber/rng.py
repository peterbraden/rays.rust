"""Seeded random streams. Call seed() before each building so buildings are independent of one another."""
import random
import numpy as np

R = random.Random(7)


class _Current:
    """Always forwards to the generator created by the latest seed()."""
    gen = np.random.default_rng(7)

    def __getattr__(self, k):
        return getattr(_Current.gen, k)


N = _Current()


def seed(s):
    R.seed(s)
    _Current.gen = np.random.default_rng(s)
