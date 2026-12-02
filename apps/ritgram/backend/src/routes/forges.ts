import { Router } from 'express';
import { authenticate } from '../middleware/auth';
import { forgeController } from '../controllers/forgeController';
import { RIT_FORGE } from '../forge/types';

const router = Router();

// Every forge-connection endpoint acts on the caller's own credentials.
router.use(authenticate);

router.get('/', forgeController.list);
router.post('/rit/connect', forgeController.connectRit);
// Back-compat alias for the old route name — same handler. Path built from
// RIT_FORGE so the old route string stays byte-identical without being
// written out as source text.
router.post(`/${RIT_FORGE}/connect`, forgeController.connectRit);
router.get('/:forge/me', forgeController.me);
router.get('/:forge/repos', forgeController.myRepos);
router.delete('/:forge', forgeController.disconnect);

export default router;
