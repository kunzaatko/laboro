# laboro item list, and its JSON into another command
Output docs/assets/demo/list.gif
Source docs/tapes/common.tape
Set Height 690
Source docs/tapes/prelude.tape
Type 'laboro item list --collection "Landmark Papers"'
Sleep 500ms
Enter
Wait /\$\s*$/
Sleep 3s
Type `laboro item enrich --item $(laboro item list --collection "Landmark Papers" --json | jq -r '.[] | select(.itemType == "journalArticle") | .key')`
Sleep 500ms
Enter
Wait /\$\s*$/
Sleep 4s
