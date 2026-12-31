# Start
## what | What Tapline does
Tapline shows every request your app or web page sends, and what the server answered. You can also change answers, slow the network down, test, and send requests yourself.
- **See:** method, address, headers, payload and response of Android apps, web pages, iPhones and programs on this computer.
- **Change:** answer for the server, block, delay or edit, without touching the code of the app.
- **Test:** write down steps, catch crashes, check every response, compare two versions.
- **Send:** keep requests in collections and send them with the sign-in of the app.
Everything stays on this computer. Nothing here uses AI or tokens, except when you connect an assistant yourself.
### Three steps to the first request
1. Connect a phone, start an emulator, or pick a browser in the sidebar.
2. Turn on the switch next to it.
3. Use your app. Requests appear in the list; click one to read it.
> pair | Connect a phone

## android | Connect an Android phone
### With a cable or an emulator
1. On the phone, open **Settings > Developer options** and turn on **USB debugging**. No Developer options? Tap **Build number** seven times in **About phone**.
2. Connect the cable and allow debugging on the phone. An emulator needs nothing.
3. Turn on the switch next to the device in the sidebar.
### Without a cable
1. Click *Connect a phone over Wi-Fi* in the sidebar.
2. On the phone, open **Developer options > Wireless debugging**, then **Pair device with QR code**, and scan the code in Tapline. The camera app cannot read it.
3. From then on the phone connects by itself whenever Wireless debugging is on and both are on the same network.
### Good to know
- No Android Studio on this computer? Click *Get adb* in the sidebar once.
- You do not set a proxy on the phone. Tapline does it, and removes it when you turn the switch off. If the computer disappears, the phone gets its network back after about 20 seconds.
- *All apps* below the device lets you pick one or more apps. The rest is passed on untouched.
- The ⋮ menu of the device has screenshots, links and test settings, which can also record the screen.
> pair | Connect a phone

## https | Read HTTPS on Android
Tapline can only read HTTPS when the app trusts it. How that works depends on the build.
- **Debug builds:** nothing to do. The app trusts Tapline while it runs. Nothing is installed on the phone.
- **Release builds for testing:** install the certificate once on each test phone. The app must also trust user certificates in its network security config.
- **Builds from the store:** cannot be read on a normal phone. That is how Android protects them.
### Install the certificate
1. Turn on the device, then click *Install HTTPS certificate* below it.
2. Follow the page that opens on the phone. Emulators with a Google APIs image are done automatically.
3. Restart the app. If a host still shows a lock, click *Try again*.
The lock means the app refused the certificate. The app keeps working, only this host cannot be read. Apps that pin their certificate always refuse.
> setup | Open the setup guide

## web | Web pages
1. Type an address below *Web* if you like, such as `localhost:3000`.
2. Turn on the switch next to the browser. On a Mac, Tapline watches the window you already have open. Allow the certificate if the Mac asks.
3. Reload the page. Its requests appear in the list.
- To start clean with separate logins, open the ⋮ menu of the browser and choose *Watch in a separate window*.
- Requests to `localhost` are captured too.
- Pages from the cache send nothing. Turn on *No caching* in the ⋮ menu at the top to see every request.

## ios | iPhone, Simulator, terminal
### iOS Simulator
1. Start the simulator. It appears below *This Mac*.
2. Click *Trust certificate* next to it.
3. Turn on *System proxy*. The simulator uses the network of the Mac.
### iPhone, or Android without Developer options
1. Open *Set up an iPhone or other phone by hand*, turn on *Inspect the phone over Wi-Fi* and scan the code with the camera.
2. Follow the page on the phone: certificate, trust, then proxy.
3. Remove the proxy in the Wi-Fi settings when you are done.
### Programs in a terminal
Open *Setup guide*, choose *Terminal*, and paste the lines into the terminal window. Only that window is affected.
> phone | Set up a phone by hand

# Look at requests
## read | Read a request
Click a row. The panel on the right has four tabs.
- *Overview*: timing, server, encryption, and why something failed.
- *Headers*: click the copy icon next to a header to copy it.
- *Payload*: what the app sent.
- *Response*: what came back.
### JSON
- *Object* opens and closes step by step, *Table* shows a list as a table, *JSON* is the full text.
- Hover a value to copy it or its path. Signed tokens (JWT) and timestamps are explained next to the value.
- *Change this value from now on* in the menu of a value makes the app receive something else.
### In the list
- A red mark means failed, a violet mark means a rule changed it.
- The bar below the duration compares requests. Orange took longer than a second.
- Right-click a row for everything else: send again, compare, mock, pin, hide the host.
- One tab per device appears on top when more than one is on.
- The switches below *Hosts* hide a host. It is still recorded, so turning it on brings its requests back.

## find | Find and filter
Type in the filter at the top. Several words must all match.
- `status:4xx` or `status:failed`
- `method:post`
- `host:api` and `app:shop`
- `type:json`
- `body:token` looks inside payloads and responses
- `slower:500ms` and `larger:100k`
- `check:failed` shows what broke one of your checks
- `-images` leaves something out
### Faster
- The tabs above the list show only API calls, streams, documents, media or errors.
- Drag over the activity at the bottom to see only that period. Click *Show all requests* to go back.
- `Cmd+F` searches inside the open response. `Cmd+Shift+F` goes to the filter.

## streams | SSE and WebSocket
Streams are read while they are open, on phones and on the web. The request stays *Open* in the list and counts its events.
1. Click the request. The Events or Messages tab shows one line for each.
2. Click a line to read it as JSON.
3. Search inside all of them, or let the list follow the newest.
- Nothing shows up for an app? Its client may skip the proxy, for example OkHttp built with `Proxy.NO_PROXY`. Remove that in test builds.
- An app that closes the stream is normal and does not count as an error.

## problems | Find problems, compare two requests
*Find problems* looks through everything captured and lists what is worth a look: calls that fail, the same request sent several times in a row, lists loaded one item at a time, slow answers, and large answers without compression.
### Compare
- Right-click a request and choose *Compare with previous call* to see what changed between two answers.
- Select one, right-click another and choose *Compare with selected request*.
- *Compare with another device* helps when it works on one phone only.
> problems | Find problems

# Change what the app gets
## rules | Rules
A rule acts on requests that match a method and a part of the address. Turn it off when you are done; requests that a rule changed have a violet mark.
- *Mock response*: Tapline answers, the server is not asked.
- *Change response value*: only one value changes, such as `data.items[0].price`. `data.items[*].price` changes all of them.
- *Block*: the app gets a 403.
- *Delay*: the answer comes later.
- *Redirect to server*: sends it to your local server, for example `http://localhost:3000`.
- *Set request header*: adds or replaces a header.
- *Pause and edit*: a window opens and you change the request or the response before it goes on.
### Quick ways
- Right-click a request and choose *Mock this response*. The recorded answer is filled in.
- With a request open, *Give the app another response* offers empty lists, null values, very long text, a server error, signed out and a slow answer. Good for testing screens.
- Give your rules and checks to a colleague: *Share rules and checks*, then *Export rules and checks*. They choose *Import rules and checks* or drop the file on the window. Imported rules are off until they are turned on.
> rules | Open rules

## network | Slow network, no network
The list next to *Test* at the top changes the network of everything that goes through Tapline.
- *Fast 4G* and *Slow 3G*: longer waits and slower downloads.
- *Unstable*: waits up to 3 seconds, and one request in five loses its connection.
- *Offline*: every request loses its connection. The app still thinks it is on Wi-Fi. For real airplane mode, use *Test settings*.
Set it back to *No throttling* afterwards.
*No caching* in the ⋮ menu makes servers send everything again instead of 304.

# Test
## session | Test session and report
For testers: write down what you do, and Tapline collects the evidence.
1. Open *Test* and choose *Start a test session*. A bar appears on top.
2. Do something in the app, write it in the bar and press `Enter`. A screenshot of the phone is added.
3. Click *Passed* or *Failed* for the step.
4. Click *Finish*, then *Save report* or *Copy for a ticket*.
- The report is one HTML page with steps, pictures, requests and crashes. It opens in any browser.
- Tokens and passwords are hidden. Other data, such as names and phone numbers in requests, is not. Look before you share.
> session | Open the test session

## crashes | Crashes and freezes
While a device is on, Tapline watches for apps that crash, freeze (ANR) or crash in native code. A message appears, and a red link below the device.
- The window shows the stack trace with the lines of your app marked, and the requests right before it.
- *Copy for a ticket* copies all of it.
> crashes | Open crashes

## conditions | Test settings of the phone
Open the ⋮ menu of a device, or *Test*, and choose *Test settings*.
- Dark mode, text size, animations, *Show touches*, *Airplane mode*.
- *End it in the background* does what Android does when memory runs low. Open the app again: the same screen and input should be there.
- *Clear its data* makes the app like a fresh installation.
- *Record the screen* saves a video of up to 3 minutes.
*Put everything back* restores the phone. Closing Tapline does the same.

## checks | Check every response
Write down what must always be true, and Tapline checks it on everything your app does.
1. Click *code is 0*, *Status below 400*, *Answers within 1 s* or *Another one*.
2. Enter a part of the address. Leave the method at *Any method* or pick one.
3. Use the app as usual. Responses that break a check are marked and count as failed.
- `code is 0` finds errors that hide behind status 200.
- `check:failed` in the filter lists them all.
> checks | Open checks

## playback | Run the app without its server
The app gets the responses that were recorded, in the same order. Good for a demo, when the server is down, and for testing the same data again and again.
1. Use the app once with the server, so there is something to play.
2. Open *Test* and choose *Run the app without its server*, then click the green button.
3. Choose what happens to requests that were not recorded: *Ask the server* or *Fail*.
4. Click *Stop playback* when you are done.
- To keep a recording for another day, use *Export shown requests (HAR)* and open it here later. The file contains tokens.
> playback | Open playback

## versions | Compare with an earlier version
Shows what a new version of the app or the server changed.
1. Use the old version. Open *Compare with an earlier recording* and keep what is in the list.
2. Install the new version and do the same steps.
3. The window lists new and missing calls, fields that are gone, more errors and slower answers, the most serious first.
> versions | Compare versions

# API client
## api | Send requests yourself
Switch to *API client* at the top of the sidebar, or press `Cmd+E`.
1. Click *New request* and enter an address, or paste a cURL command.
2. Fill in *Parameters*, *Body*, *Headers* and *Authorization*.
3. Press `Cmd+Enter` to send and `Cmd+S` to save.
- *From the app* in *Authorization* uses what the app on your phone sends right now. No copying of tokens; it goes only to the same server.
- Write `{{name}}` for a variable. `{{$uuid}}` and `{{$timestamp}}` are made up each time.
- *After response* keeps a value for the next request, such as a token, and checks the answer.
- Mark an environment as production, and Tapline asks before it sends anything that can change data.
> api | New request

## collections | Collections and environments
- *From traffic* builds a collection from what your app has sent: one request for each endpoint, with ids and server as variables. Passwords and tokens are left out.
- *Import* reads Postman and Hoppscotch collections and environments, and OpenAPI in JSON.
- The ⋮ menu of a folder has *Run all requests*, *Authorization* for everything inside, and *Export for Postman*.
- Switch the environment at the top right to send the same requests to dev, staging or production.
> collection | Build a collection from traffic

## toapp | From the API client to the app
- *Send to the app* gives the app the response you just received, or a version of it: empty, null, long text, error, signed out or slow. Open the screen in the app again to see it. Click *Stop* when done.
- Tapline remembers how a response looked. When fields are gone or change their type, *Response changed* appears before your users notice.
- *Compare with another environment* sends the request to both and shows the difference.

# Share and help
## share | Report a bug, share requests
- Right-click a request, or use *Copy as*, and choose *Copy bug report (Markdown)*. It has the address, time, headers, both bodies and a cURL command, with tokens and passwords hidden.
- *Copy as cURL* and *Copy as OkHttp (Kotlin)* include the real token, so the call works. Do not paste them in public places.
- *Copy response as Kotlin data class* and *Copy response as TypeScript* write the types for you.
- *Export shown requests (HAR)* saves the list for Tapline, Chrome or Charles. It includes cookies and tokens.

## ai | Claude and other assistants
Claude Code, Cursor and others can read requests, find problems and add rules. This is off until you turn it on. Only then does your assistant use its own tokens.
1. Open *Settings* and turn on *Let assistants on this computer read captured traffic*.
2. Click *Copy command for Claude Code* and run it once in a terminal.
3. Ask, for example: "Why does the listing screen show no data?"
- *Hide tokens and passwords* is on. Other data in bodies is visible to the assistant.
- Assistants never change data on production.
> settings | Open settings

## trouble | When something does not work
### Nothing appears in the list
- Is the switch of the device on, and does Tapline show *Recording* at the top left?
- Clear the filter, and look at the hosts and tabs. Something may be hidden.
- One app was picked below the device? Then others are not shown.
- The client of the app may skip the proxy (`Proxy.NO_PROXY`, or Flutter until you set `findProxy`).
### The app has no network, or a lock appears
- The app does not trust the certificate. Read "Read HTTPS on Android", then click *Try again*.
- After installing the certificate, restart the app.
- Turn the switch of the device off and on.
### The phone is not found
- Cable: does it say *Allow USB debugging on the phone*? Look at the phone.
- Wi-Fi: same network for both, Wireless debugging on, and Tapline allowed under **System Settings > Privacy & Security > Local Network** on the Mac. Guest networks and VPNs often block this.
- On Xiaomi, Oppo and Vivo, also turn on **USB debugging (Security settings)**.
### The browser shows a certificate warning
Restart the browser once after the certificate was added. Your tabs come back.
> settings | Open settings

## update | Updates, log, removing Tapline
The version is at the bottom right. It turns into a button when there is a newer one.
1. Click it. The window shows your version, the newest one and everything that changed in between.
2. Click *Update and restart*. Tapline gets the new version, installs it and opens again.
- The restart clears the list and turns devices off. Export requests that you need first. With a test session, Tapline waits until you have saved the report and click *Restart now*.
- After the update, the same window tells what is new.
- *Look for updates* asks at once. By itself Tapline asks when it starts and every six hours.
- *Save log* in *About Tapline* writes a file that tells what Tapline did. Send it along when something does not work. It has no requests, tokens or passwords.
- *Remove Tapline from this computer* in *About Tapline* deletes the app, its settings and its certificate. Phones get their own settings back first.
> update | Open Updates

## keys | Shortcuts
- `Cmd+P` all commands: type what you want to do
- `Cmd+F` search in the response, or go to the filter
- `Cmd+Shift+F` go to the filter
- `Cmd+K` clear the list, except pinned requests
- `Cmd+R` send the selected request again
- `Cmd+E` switch between traffic and API client
- `Cmd+N` new request
- `Cmd+1` to `Cmd+9` the tabs of your devices
- `Cmd+Up` and `Cmd+Down` first and newest request
- `Up`, `Down` and `Esc` move through the list, close the panel
- `Cmd+Enter`, `Cmd+S` and `Cmd+W` send, save and close a request in the API client
- `Cmd+,` settings
- `F1` this guide
