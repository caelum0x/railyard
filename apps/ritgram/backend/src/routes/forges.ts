import { Router } from 'express';
import { authenticate } from '../middleware/auth';
import { forgeController } from '../controllers/forgeController';

const router = Router();

// Every forge-connection endpoint acts on the caller's own credentials.
router.use(authenticate);

router.get('/', forgeController.list);
router.post('/gitea/connect', forgeController.connectGitea);
router.get('/:forge/me', forgeController.me);
router.get('/:forge/repos', forgeController.myRepos);
router.delete('/:forge', forgeController.disconnect);

export default router;
