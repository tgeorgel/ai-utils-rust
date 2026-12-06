# Add CSV export to the reports page

## Runner
any

## Model
sonnet

## Project
demo-proj

## Depends-on
`2026-11-02_report-api.md` - the export reuses its query

## Context
The reports page lists monthly totals. Users want to download them.

## Acceptance Criteria
- [ ] A "Download CSV" button appears on the reports page
- [ ] The file has one row per month

## Precondition
```sh
test -d src/reports
```
