import { Response, NextFunction } from 'express';
import { AuthRequest } from './auth';
import { cache } from '../services/redisService';

interface CachedEntry {
  status: number;
  data: unknown;
}

export const cacheMiddleware = (ttl: number = 300) => {
  return async (req: AuthRequest, res: Response, next: NextFunction) => {
    if (req.method !== 'GET') {
      return next();
    }

    const key = `cache:${req.originalUrl}:${req.userId || 'guest'}`;

    try {
      const cached = await cache.get(key) as CachedEntry | null;
      if (cached) {
        return res.status(cached.status).json(cached.data);
      }

      const originalJson = res.json.bind(res);
      res.json = (data: unknown) => {
        // Only cache successful responses. Previously every response body
        // (including a 404 ApiError's JSON) was cached and replayed via the
        // bare `res.json(cached)` above, which defaults to HTTP 200 since no
        // `res.status()` call preceded it — so a real 404 for a nonexistent
        // user/resource got cached once, then served back as a fake 200 for
        // the rest of the TTL. Confirmed live: GET /api/v1/users/:id for a
        // made-up username returned the correct 404 on the DB miss, then 200
        // with the same "user_not_found" body on every subsequent request.
        if (res.statusCode < 400) {
          cache.set(key, { status: res.statusCode, data }, ttl);
        }
        return originalJson(data);
      };

      next();
    } catch (error) {
      next();
    }
  };
};
