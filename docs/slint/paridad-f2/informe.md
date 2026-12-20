# Flutter → Slint parity

Threshold: SSIM ≥ 0.97, boxes ±2.0 px (texts and `-btn` buttons: x, y, height; Jugar buttons: right edge, y, height).

| scene | SSIM | boxes | pixels ΔE>10 | status |
|---|---|---|---|---|
| accounts_panel_es | 0.9778 | 8/8 | 1.62 % | ok |
| crash_banner_es | 0.9738 | 20/20 | 2.36 % | ok |
| home_downloading_es | 0.9700 | 20/20 | 2.52 % | ok |
| home_empty_en | 0.9706 | 8/8 | 1.94 % | ok |
| home_error_es | 0.9720 | 20/20 | 2.41 % | ok |
| home_es | 0.9758 | 19/19 | 2.13 % | ok |
| home_style_aurora_es | 0.9755 | 19/19 | 2.08 % | ok |
| home_style_graphite_es | 0.9757 | 19/19 | 2.15 % | ok |
| home_style_landscape_es | 0.9731 | 19/19 | 2.27 % | ok |
| home_style_sebaspi_es | 0.9701 | 19/19 | 2.51 % | ok |
| instances_empty_es | 0.9853 | 9/9 | 1.24 % | ok |
| instances_grid_es | 0.9798 | 24/24 | 1.61 % | ok |
| instances_list_en | 0.9831 | 23/23 | 1.65 % | ok |
| instances_noresults_es | 0.9915 | 8/8 | 0.83 % | ok |
| instances_search_es | 0.9892 | 11/11 | 0.91 % | ok |
| ms_login_es | 0.9727 | 8/8 | 1.8 % | ok |
| offline_account_en | 0.9753 | 6/6 | 1.66 % | ok |
| shard_account_es | 0.9742 | 7/7 | 1.74 % | ok |
| skins_es | 0.9758 | 17/17 | 1.54 % | ok |
| skins_offline_en | 0.9766 | 5/5 | 1.61 % | ok |
| update_banner_es | 0.9727 | 20/20 | 2.39 % | ok |
| web_home_graphite_es | 0.9755 | 19/19 | 2.29 % | ok |

## accounts_panel_es: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| card-0 | extra | — | (108.0, 127.0, 273.0, 232.0) | — |
| card-0-icon | extra | — | (125.0, 208.0, 48.0, 48.0) | — |
| card-0-play | extra | — | (272.0, 140.0, 96.0, 34.0) | — |
| card-1 | extra | — | (397.0, 127.0, 273.0, 232.0) | — |
| card-1-icon | extra | — | (414.0, 208.0, 48.0, 48.0) | — |
| card-1-play | extra | — | (561.0, 140.0, 96.0, 34.0) | — |
| card-2 | extra | — | (686.0, 127.0, 273.0, 232.0) | — |
| card-2-icon | extra | — | (703.0, 208.0, 48.0, 48.0) | — |
| card-2-play | extra | — | (850.0, 140.0, 96.0, 34.0) | — |
| card-3 | extra | — | (975.0, 127.0, 273.0, 232.0) | — |
| card-3-icon | extra | — | (992.0, 208.0, 48.0, 48.0) | — |
| card-3-play | extra | — | (1139.0, 140.0, 96.0, 34.0) | — |
| card-4 | extra | — | (108.0, 375.0, 273.0, 232.0) | — |
| card-4-icon | extra | — | (125.0, 456.0, 48.0, 48.0) | — |
| card-4-play | extra | — | (272.0, 388.0, 96.0, 34.0) | — |
| new | extra | — | (1083.0, 55.0, 165.0, 48.0) | — |
| search | extra | — | (587.0, 55.0, 300.0, 48.0) | — |
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |
| trash | extra | — | (1023.0, 55.0, 48.0, 48.0) | — |
| txt-count | extra | — | (108.0, 83.0, 76.0, 20.0) | — |
| txt-title | extra | — | (108.0, 48.0, 126.0, 31.0) | — |
| view-toggle | extra | — | (899.0, 63.0, 112.0, 40.0) | — |

## home_empty_en: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| empty-action | extra | — | (443.5, 513.5, 149.0, 48.0) | — |

## instances_empty_es: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| empty-action | extra | — | (595.5, 517.5, 165.0, 48.0) | — |

## ms_login_es: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| card-0 | extra | — | (108.0, 127.0, 273.0, 232.0) | — |
| card-0-icon | extra | — | (125.0, 208.0, 48.0, 48.0) | — |
| card-0-play | extra | — | (272.0, 140.0, 96.0, 34.0) | — |
| card-1 | extra | — | (397.0, 127.0, 273.0, 232.0) | — |
| card-1-icon | extra | — | (414.0, 208.0, 48.0, 48.0) | — |
| card-1-play | extra | — | (561.0, 140.0, 96.0, 34.0) | — |
| card-2 | extra | — | (686.0, 127.0, 273.0, 232.0) | — |
| card-2-icon | extra | — | (703.0, 208.0, 48.0, 48.0) | — |
| card-2-play | extra | — | (850.0, 140.0, 96.0, 34.0) | — |
| card-3 | extra | — | (975.0, 127.0, 273.0, 232.0) | — |
| card-3-icon | extra | — | (992.0, 208.0, 48.0, 48.0) | — |
| card-3-play | extra | — | (1139.0, 140.0, 96.0, 34.0) | — |
| card-4 | extra | — | (108.0, 375.0, 273.0, 232.0) | — |
| card-4-icon | extra | — | (125.0, 456.0, 48.0, 48.0) | — |
| card-4-play | extra | — | (272.0, 388.0, 96.0, 34.0) | — |
| new | extra | — | (1083.0, 55.0, 165.0, 48.0) | — |
| search | extra | — | (587.0, 55.0, 300.0, 48.0) | — |
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |
| trash | extra | — | (1023.0, 55.0, 48.0, 48.0) | — |
| txt-count | extra | — | (108.0, 83.0, 76.0, 20.0) | — |
| txt-title | extra | — | (108.0, 48.0, 126.0, 31.0) | — |
| view-toggle | extra | — | (899.0, 63.0, 112.0, 40.0) | — |

## offline_account_en: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| card-0 | extra | — | (108.0, 127.0, 273.0, 232.0) | — |
| card-0-icon | extra | — | (125.0, 208.0, 48.0, 48.0) | — |
| card-0-play | extra | — | (272.0, 140.0, 96.0, 34.0) | — |
| card-1 | extra | — | (397.0, 127.0, 273.0, 232.0) | — |
| card-1-icon | extra | — | (414.0, 208.0, 48.0, 48.0) | — |
| card-1-play | extra | — | (561.0, 140.0, 96.0, 34.0) | — |
| card-2 | extra | — | (686.0, 127.0, 273.0, 232.0) | — |
| card-2-icon | extra | — | (703.0, 208.0, 48.0, 48.0) | — |
| card-2-play | extra | — | (850.0, 140.0, 96.0, 34.0) | — |
| card-3 | extra | — | (975.0, 127.0, 273.0, 232.0) | — |
| card-3-icon | extra | — | (992.0, 208.0, 48.0, 48.0) | — |
| card-3-play | extra | — | (1139.0, 140.0, 96.0, 34.0) | — |
| card-4 | extra | — | (108.0, 375.0, 273.0, 232.0) | — |
| card-4-icon | extra | — | (125.0, 456.0, 48.0, 48.0) | — |
| card-4-play | extra | — | (272.0, 388.0, 96.0, 34.0) | — |
| new | extra | — | (1099.0, 55.0, 149.0, 48.0) | — |
| search | extra | — | (603.0, 55.0, 300.0, 48.0) | — |
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |
| trash | extra | — | (1039.0, 55.0, 48.0, 48.0) | — |
| txt-count | extra | — | (108.0, 83.0, 73.0, 20.0) | — |
| txt-title | extra | — | (108.0, 48.0, 120.0, 31.0) | — |
| view-toggle | extra | — | (915.0, 63.0, 112.0, 40.0) | — |

## shard_account_es: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| card-0 | extra | — | (108.0, 127.0, 273.0, 232.0) | — |
| card-0-icon | extra | — | (125.0, 208.0, 48.0, 48.0) | — |
| card-0-play | extra | — | (272.0, 140.0, 96.0, 34.0) | — |
| card-1 | extra | — | (397.0, 127.0, 273.0, 232.0) | — |
| card-1-icon | extra | — | (414.0, 208.0, 48.0, 48.0) | — |
| card-1-play | extra | — | (561.0, 140.0, 96.0, 34.0) | — |
| card-2 | extra | — | (686.0, 127.0, 273.0, 232.0) | — |
| card-2-icon | extra | — | (703.0, 208.0, 48.0, 48.0) | — |
| card-2-play | extra | — | (850.0, 140.0, 96.0, 34.0) | — |
| card-3 | extra | — | (975.0, 127.0, 273.0, 232.0) | — |
| card-3-icon | extra | — | (992.0, 208.0, 48.0, 48.0) | — |
| card-3-play | extra | — | (1139.0, 140.0, 96.0, 34.0) | — |
| card-4 | extra | — | (108.0, 375.0, 273.0, 232.0) | — |
| card-4-icon | extra | — | (125.0, 456.0, 48.0, 48.0) | — |
| card-4-play | extra | — | (272.0, 388.0, 96.0, 34.0) | — |
| new | extra | — | (1083.0, 55.0, 165.0, 48.0) | — |
| search | extra | — | (587.0, 55.0, 300.0, 48.0) | — |
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |
| trash | extra | — | (1023.0, 55.0, 48.0, 48.0) | — |
| txt-count | extra | — | (108.0, 83.0, 76.0, 20.0) | — |
| txt-title | extra | — | (108.0, 48.0, 126.0, 31.0) | — |
| view-toggle | extra | — | (899.0, 63.0, 112.0, 40.0) | — |

## skins_es: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |

## skins_offline_en: boxes out of tolerance

| box | status | Flutter | Slint | Δ max |
|---|---|---|---|---|
| titlebar | extra | — | (76.0, 0.0, 1204.0, 44.0) | — |
