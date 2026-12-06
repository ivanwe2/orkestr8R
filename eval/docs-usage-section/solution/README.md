# csvtool

csvtool converts CSV files to JSON. Point it at a CSV file and it reads the rows, using the first
row as the field names, and writes each row out as a JSON object. It's a small command-line tool
written in Python; see `csvtool.py` for the options it takes.

## Usage

```
python csvtool.py --input data.csv
```

Options:

- `--input PATH`: the CSV file to read (required). Its first row is used as the field names.
- `--output PATH`: where the JSON goes; defaults to stdout when not given.
- `--verbose`: print each row as it's read.