---
name: lang-php
description: Modern PHP conventions, Composer workflow, security and common pitfalls. Use when writing, reviewing, debugging or refactoring PHP code, or when working in a Composer, Laravel, Symfony or WordPress project.
---

# PHP

## Workflow
- Read `composer.json` first: the PHP version under `require`, the autoload rules, and `scripts` (often `composer test`, `composer lint`). Use only language features that version supports.
- `composer install` follows `composer.lock`; do not run `composer update` for everything to add one package, use `composer require vendor/package`.
- Prefer the project's own tools in `vendor/bin`: `phpunit` or `pest`, `phpstan` or `psalm`, `pint` or `php-cs-fixer`. `php -l file.php` is a quick syntax check.
- In a framework, use its way: `php artisan` (Laravel), `php bin/console` (Symfony), hooks and core functions (WordPress).

## Style
- Follow the project's formatter, else PER Coding Style / PSR-12. Classes are `PascalCase`, methods `camelCase`, constants `UPPER_SNAKE_CASE`. WordPress has its own standard (snake_case functions, tabs).
- Start new files with `declare(strict_types=1);` where the project does. Type parameters, returns and properties; describe array shapes in PHPDoc (`@param list<User> $users`).
- Prefer constructor promotion and `readonly` (8.1+ for properties), enums over class constants, `match` over long `switch`, and early returns.
- Leave out the closing `?>` in files that hold only PHP: whitespace after it is sent as output.

## Layout
- PSR-4 autoloading: one class per file, namespace mirrors the directory (usually `src/` or `app/`, tests in `tests/`). Run `composer dump-autoload` after changing the autoload rules.
- Only the public folder is served by the web server; keep config, `vendor` and `.env` outside it.

## Security
- SQL: prepared statements with bound values (PDO, mysqli or the query builder); never put input into the query string.
- HTML: escape on output with `htmlspecialchars($v, ENT_QUOTES, 'UTF-8')` or the template engine's default escaping (`{{ }}` in Blade and Twig, not `{!! !!}` or `|raw`).
- Passwords: `password_hash` and `password_verify`. Tokens: `random_bytes`. Compare secrets with `hash_equals`.
- Never `unserialize` untrusted data (use JSON), and never pass input to `include`, `eval` or a shell. Check uploads by content and store them under a generated name.

## Pitfalls
- `==` converts types: use `===`, and pass `true` as the third argument of `in_array` and `array_search`.
- `strpos` returns `0` for a match at the start: compare with `!== false`, or use `str_contains` (8.0+).
- `empty("0")` is true; `isset` is false for a key that holds `null` (`array_key_exists` is not).
- After `foreach ($a as &$v)` the reference lives on: `unset($v)`, or avoid the reference.
- `array_filter` keeps the keys: use `array_values` before encoding as a JSON list.
- `strlen` and `substr` count bytes: use the `mb_*` functions for text.
- Prefer `DateTimeImmutable`: `DateTime::modify` changes the object in place. `json_decode` fails silently without `JSON_THROW_ON_ERROR`.
- Queries inside a loop (N+1): load relations up front.

## Before finishing
Run the tests, the static analysis and the formatter the project has, and make sure no `var_dump`, `dd` or `print_r` is left behind.
