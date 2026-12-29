Car and stage lookup tables for DiRT Rally 2.0, converted from
[ErlerPhilipp/dr2_logger](https://github.com/ErlerPhilipp/dr2_logger) (`source/dirt_rally/car_data_dr2.py` and
`track_data_dr2.py`), which adapted them from
[soong-construction/dirt-rally-time-recorder](https://github.com/soong-construction/dirt-rally-time-recorder).

- `cars.tsv`: class, max revs, idle revs, gears, name. Revs are as the game sends them (divided by 10).
- `tracks.tsv`: stage length in metres, start position (z), name.

MIT License. Copyright (c) 2019-2020 ErlerPhilipp. The full licence text is the same as in `../../LICENSE`, with that
copyright line.

`vehicles.tsv` is our own table: the number a car has in the game's ghosts, its class and its name as in `cars.tsv`. Which number
is which car was looked up in [winrid/dirtforever](https://github.com/winrid/dirtforever) (`dr2server/game_data.py`).
