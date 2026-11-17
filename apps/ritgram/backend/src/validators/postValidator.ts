import { body, param, query } from 'express-validator';

export const createPostValidator = [
  body('content')
    .optional()
    .trim()
    .isLength({ max: 2200 })
    .withMessage('Content must not exceed 2200 characters'),
  // NOTE: intentionally no .escape() here — React already HTML-escapes all
  // rendered text (PostCard/RenderedContent never uses dangerouslySetInnerHTML
  // for post content), so entity-escaping on write only mangled literal "/"
  // characters (https://example.com -> https:&#x2F;&#x2F;example.com),
  // silently breaking link detection + link previews for every post with a
  // URL. Keep length/required validation; sanitize at render time instead.
  body('mediaType')
    .optional()
    .isIn(['image', 'code', 'video', 'text'])
    .withMessage('Media type must be image, code, video, or text'),
  body('codeSnippet')
    .optional()
    .isString()
    .withMessage('Code snippet must be a string'),
  body('language')
    .optional()
    .isString()
    .isLength({ max: 50 })
    .withMessage('Language must be a string with max 50 characters'),
  body('hashtags')
    .optional()
    .isArray()
    .withMessage('Hashtags must be an array'),
  body('hashtags.*')
    .optional()
    .isString()
    .isLength({ max: 50 })
    .withMessage('Each hashtag must be a string with max 50 characters'),
  body('mentions')
    .optional()
    .isArray()
    .withMessage('Mentions must be an array'),
  body('mentions.*')
    .optional()
    .isString()
    .withMessage('Each mention must be a string'),
  body('githubRepoId')
    .optional()
    .isString()
    .withMessage('GitHub repo ID must be a string'),
];

export const createPostFromCheckpointValidator = [
  body('checkpointId')
    .trim()
    .notEmpty()
    .withMessage('checkpointId is required')
    .isString()
    .isLength({ min: 1, max: 128 })
    .withMessage('checkpointId must be between 1 and 128 characters'),
  body('projectId')
    .trim()
    .notEmpty()
    .withMessage('projectId is required')
    .isString()
    .isLength({ min: 1, max: 128 })
    .withMessage('projectId must be between 1 and 128 characters'),
  body('message')
    .optional()
    .trim()
    .isString()
    .isLength({ max: 2200 })
    .withMessage('message must not exceed 2200 characters'),
  body('visibility')
    .optional()
    .isIn(['public', 'followers', 'private'])
    .withMessage('visibility must be one of: public, followers, private'),
];

export const getPostsValidator = [
  query('page')
    .optional()
    .isInt({ min: 1 })
    .withMessage('Page must be a positive integer')
    .toInt(),
  query('limit')
    .optional()
    .isInt({ min: 1, max: 50 })
    .withMessage('Limit must be between 1 and 50')
    .toInt(),
  query('userId')
    .optional()
    .isString()
    .withMessage('User ID must be a string'),
  query('username')
    .optional()
    .isString()
    .isLength({ max: 64 })
    .withMessage('Username must be a string'),
];

export const postIdValidator = [
  param('id')
    .notEmpty()
    .withMessage('Post ID is required')
    .isString()
    .withMessage('Post ID must be a string'),
];

// Mirrors createPostValidator (also no .escape() — same reasoning: React
// auto-escapes on render, see the NOTE above). Edit requires non-empty
// content since the edit UI never attaches new media.
export const updatePostValidator = [
  param('id')
    .notEmpty()
    .withMessage('Post ID is required')
    .isString()
    .withMessage('Post ID must be a string'),
  body('content')
    .trim()
    .notEmpty()
    .withMessage('Content is required')
    .isLength({ max: 2200 })
    .withMessage('Content must not exceed 2200 characters'),
  body('hashtags')
    .optional()
    .isArray()
    .withMessage('Hashtags must be an array'),
  body('hashtags.*')
    .optional()
    .isString()
    .isLength({ max: 50 })
    .withMessage('Each hashtag must be a string with max 50 characters'),
  body('repositoryId')
    .optional()
    .isString()
    .withMessage('repositoryId must be a string'),
];

export const createCommentValidator = [
  param('id')
    .notEmpty()
    .withMessage('Post ID is required')
    .isString()
    .withMessage('Post ID must be a string'),
  // NOTE: intentionally no .escape() here — same reasoning as
  // createPostValidator above: every renderer of comment.content
  // (CommentThread.tsx via linkifyText, RealTimeComments.tsx via plain
  // JSX) relies on React's own auto-escaping, never dangerouslySetInnerHTML.
  // .escape() only HTML-entity-mangled literal "/" in comment URLs
  // (https://x.com -> https:&#x2F;&#x2F;x.com as stored).
  body('content')
    .trim()
    .notEmpty()
    .withMessage('Comment content is required')
    .isLength({ min: 1, max: 500 })
    .withMessage('Comment must be between 1 and 500 characters'),
];

export const getCommentsValidator = [
  param('id')
    .notEmpty()
    .withMessage('Post ID is required')
    .isString()
    .withMessage('Post ID must be a string'),
  query('page')
    .optional()
    .isInt({ min: 1 })
    .withMessage('Page must be a positive integer')
    .toInt(),
  query('limit')
    .optional()
    .isInt({ min: 1, max: 50 })
    .withMessage('Limit must be between 1 and 50')
    .toInt(),
];

