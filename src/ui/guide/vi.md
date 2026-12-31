# Bắt đầu
## what | Tapline làm được gì
Tapline cho thấy mọi request mà app hoặc trang web của bạn gửi đi, và server trả về gì. Bạn còn có thể đổi response, làm chậm mạng, test, và tự gửi request.
- **Xem:** method, địa chỉ, header, payload và response của app Android, trang web, iPhone và chương trình trên máy tính này.
- **Thay đổi:** trả lời thay server, chặn, làm chậm hoặc sửa, không phải đụng tới code của app.
- **Test:** ghi lại các bước, bắt crash, kiểm tra mọi response, so sánh hai phiên bản.
- **Gửi:** lưu request vào collection và gửi bằng chính thông tin đăng nhập của app.
Mọi thứ nằm trên máy tính này. Không có phần nào dùng AI hay tốn token, trừ khi bạn tự kết nối một trợ lý AI.
### Ba bước để thấy request đầu tiên
1. Kết nối điện thoại, khởi động emulator, hoặc chọn một trình duyệt ở thanh bên.
2. Bật công tắc bên cạnh.
3. Dùng app của bạn. Request hiện trong danh sách; bấm vào để đọc.
> pair | Kết nối điện thoại

## android | Kết nối điện thoại Android
### Dùng cáp hoặc emulator
1. Trên điện thoại, mở **Settings (Cài đặt) > Developer options (Tùy chọn cho nhà phát triển)** và bật **USB debugging (Gỡ lỗi qua USB)**. Chưa có mục này? Chạm **Build number (Số hiệu bản tạo)** bảy lần trong **About phone**.
2. Cắm cáp và cho phép gỡ lỗi trên điện thoại. Emulator thì không cần làm gì.
3. Bật công tắc bên cạnh thiết bị ở thanh bên.
### Không dùng cáp
1. Bấm *Connect a phone over Wi-Fi* ở thanh bên.
2. Trên điện thoại, mở **Developer options > Wireless debugging (Gỡ lỗi qua Wi-Fi)**, chọn **Pair device with QR code (Ghép nối bằng mã QR)** rồi quét mã trong Tapline. App camera không đọc được mã này.
3. Từ đó điện thoại tự kết nối mỗi khi Wireless debugging đang bật và hai máy cùng mạng.
### Nên biết
- Máy này không có Android Studio? Bấm *Get adb* ở thanh bên một lần.
- Không phải đặt proxy trên điện thoại. Tapline tự đặt, và tự gỡ khi bạn tắt công tắc. Nếu máy tính mất kết nối, điện thoại có mạng lại sau khoảng 20 giây.
- *All apps* bên dưới thiết bị cho bạn chọn một hoặc nhiều app. Phần còn lại được cho đi qua nguyên vẹn.
- Menu ⋮ của thiết bị có chụp màn hình, mở link và cài đặt test, trong đó có cả quay màn hình.
> pair | Kết nối điện thoại

## https | Đọc HTTPS trên Android
Tapline chỉ đọc được HTTPS khi app tin Tapline. Cách làm tùy theo bản build.
- **Bản debug:** không cần làm gì. App tin Tapline trong lúc chạy. Không cài gì lên điện thoại.
- **Bản release để test:** cài chứng chỉ một lần trên mỗi máy test. App cũng phải tin chứng chỉ do người dùng cài trong network security config.
- **Bản tải từ store:** không đọc được trên điện thoại thường. Đó là cách Android bảo vệ app.
### Cài chứng chỉ
1. Bật thiết bị, rồi bấm *Install HTTPS certificate* bên dưới.
2. Làm theo trang vừa mở trên điện thoại. Emulator dùng image Google APIs được làm tự động.
3. Khởi động lại app. Nếu host vẫn còn hình ổ khóa, bấm *Try again*.
Hình ổ khóa nghĩa là app từ chối chứng chỉ. App vẫn chạy bình thường, chỉ là không đọc được host đó. App có ghim chứng chỉ thì luôn từ chối.
> setup | Mở hướng dẫn thiết lập

## web | Trang web
1. Nếu muốn, nhập địa chỉ bên dưới mục *Web*, ví dụ `localhost:3000`.
2. Bật công tắc bên cạnh trình duyệt. Trên Mac, Tapline theo dõi đúng cửa sổ bạn đang mở. Cho phép chứng chỉ nếu máy Mac hỏi.
3. Tải lại trang. Request của trang hiện trong danh sách.
- Muốn bắt đầu sạch với đăng nhập riêng, mở menu ⋮ của trình duyệt và chọn *Watch in a separate window*.
- Request tới `localhost` cũng được ghi.
- Trang lấy từ cache thì không gửi request. Bật *No caching* trong menu ⋮ phía trên để thấy mọi request.

## ios | iPhone, Simulator, terminal
### iOS Simulator
1. Khởi động simulator. Nó hiện trong mục *This Mac*.
2. Bấm *Trust certificate* bên cạnh.
3. Bật *System proxy*. Simulator dùng mạng của máy Mac.
### iPhone, hoặc Android không có Developer options
1. Mở *Set up an iPhone or other phone by hand*, bật *Inspect the phone over Wi-Fi* và quét mã bằng camera.
2. Làm theo trang trên điện thoại: cài chứng chỉ, bật tin cậy, rồi đặt proxy.
3. Gỡ proxy trong cài đặt Wi-Fi khi xong.
### Chương trình trong terminal
Mở *Setup guide*, chọn *Terminal*, rồi dán các dòng đó vào cửa sổ terminal. Chỉ cửa sổ đó bị ảnh hưởng.
> phone | Thiết lập điện thoại bằng tay

# Xem request
## read | Đọc một request
Bấm vào một dòng. Khung bên phải có bốn mục.
- *Overview*: thời gian từng bước, server, mã hóa, và lý do khi bị lỗi.
- *Headers*: bấm biểu tượng sao chép cạnh từng header để sao chép.
- *Payload*: những gì app gửi đi.
- *Response*: những gì server trả về.
### JSON
- *Object* mở và gập từng tầng, *Table* hiện danh sách dạng bảng, *JSON* là toàn bộ nội dung.
- Đưa chuột lên một giá trị để sao chép giá trị hoặc đường dẫn. Token JWT và mốc thời gian được giải nghĩa ngay bên cạnh.
- *Change this value from now on* trong menu của một giá trị làm cho app nhận giá trị khác.
### Trong danh sách
- Dấu đỏ là lỗi, dấu tím là đã bị quy tắc thay đổi.
- Thanh dưới cột thời gian giúp so sánh các request. Màu cam là lâu hơn một giây.
- Bấm chuột phải vào một dòng để có các thao tác khác: gửi lại, so sánh, giả lập, ghim, ẩn host.
- Khi có nhiều thiết bị đang bật, phía trên có một tab cho mỗi thiết bị.
- Công tắc trong mục *Hosts* dùng để ẩn một host. Request vẫn được ghi, nên bật lại là thấy đủ.

## find | Tìm và lọc
Gõ vào ô lọc phía trên. Nếu có nhiều từ thì phải khớp tất cả.
- `status:4xx` hoặc `status:failed`
- `method:post`
- `host:api` và `app:shop`
- `type:json`
- `body:token` tìm trong payload và response
- `slower:500ms` và `larger:100k`
- `check:failed` hiện những gì vi phạm điều kiện kiểm tra
- `-images` bỏ ra những gì khớp
### Nhanh hơn
- Các tab phía trên danh sách chỉ hiện API, stream, tài liệu, media hoặc lỗi.
- Kéo trên phần hoạt động ở dưới cùng để chỉ xem khoảng thời gian đó. Bấm *Show all requests* để quay lại.
- `Cmd+F` tìm trong response đang mở. `Cmd+Shift+F` chuyển tới ô lọc.

## streams | SSE và WebSocket
Stream được đọc ngay khi còn đang mở, cả trên điện thoại lẫn web. Request có trạng thái *Open* trong danh sách và đếm số event.
1. Bấm vào request. Tab Event hoặc Tin nhắn hiện mỗi event một dòng.
2. Bấm vào một dòng để đọc dạng JSON.
3. Tìm trong tất cả các dòng, hoặc để danh sách tự chạy theo dòng mới nhất.
- Không thấy gì từ app? Có thể client bỏ qua proxy, ví dụ OkHttp tạo với `Proxy.NO_PROXY`. Hãy bỏ phần đó trong bản test.
- App tự đóng stream là bình thường và không tính là lỗi.

## problems | Tìm vấn đề, so sánh hai request
*Find problems* xem lại toàn bộ traffic đã ghi và liệt kê những gì đáng chú ý: API bị lỗi, cùng một request gửi nhiều lần liên tiếp, danh sách tải từng phần tử một, trả lời chậm, và response lớn mà không nén.
### So sánh
- Bấm chuột phải vào một request và chọn *Compare with previous call* để xem hai response khác nhau ở đâu.
- Chọn một request, bấm chuột phải vào request khác rồi chọn *Compare with selected request*.
- *Compare with another device* hữu ích khi chỉ chạy đúng trên một máy.
> problems | Tìm vấn đề

# Thay đổi những gì app nhận
## rules | Quy tắc
Quy tắc áp dụng cho request khớp method và một phần địa chỉ. Nhớ tắt khi xong; request bị quy tắc thay đổi có dấu tím.
- *Mock response*: Tapline trả lời, không hỏi server.
- *Change response value*: chỉ đổi một giá trị, ví dụ `data.items[0].price`. `data.items[*].price` đổi tất cả phần tử.
- *Block*: app nhận mã 403.
- *Delay*: response tới trễ hơn.
- *Redirect to server*: chuyển về server trên máy bạn, ví dụ `http://localhost:3000`.
- *Set request header*: thêm hoặc thay một header.
- *Pause and edit*: một cửa sổ mở ra để bạn sửa request hoặc response trước khi cho đi tiếp.
### Cách nhanh
- Bấm chuột phải vào request và chọn *Mock this response*. Response đã ghi được điền sẵn.
- Khi đang mở một request, *Give the app another response* có sẵn danh sách rỗng, giá trị null, chữ rất dài, lỗi server, bị đăng xuất và trả lời chậm. Rất hợp để test màn hình.
- Đưa quy tắc và điều kiện kiểm tra cho đồng nghiệp: *Share rules and checks*, rồi *Export rules and checks*. Người nhận chọn *Import rules and checks* hoặc kéo file vào cửa sổ. Quy tắc nhập vào sẽ tắt cho tới khi được bật.
> rules | Mở quy tắc

## network | Mạng chậm, mất mạng
Danh sách bên cạnh nút *Test* phía trên thay đổi mạng của mọi thứ đi qua Tapline.
- *Fast 4G* và *Slow 3G*: chờ lâu hơn và tải chậm hơn.
- *Unstable*: chờ tới 3 giây, và cứ năm request thì một request mất kết nối.
- *Offline*: mọi request đều mất kết nối. App vẫn tưởng là đang có Wi-Fi. Muốn bật chế độ máy bay thật, dùng *Test settings*.
Xong thì chọn lại *No throttling*.
*No caching* trong menu ⋮ làm server gửi lại toàn bộ thay vì trả 304.

# Test
## session | Phiên test và báo cáo
Dành cho QC: bạn ghi lại thao tác, Tapline gom bằng chứng.
1. Mở *Test* và chọn *Start a test session*. Một thanh hiện ra phía trên.
2. Thao tác trong app, ghi lại vào thanh đó rồi nhấn `Enter`. Ảnh màn hình điện thoại được thêm vào.
3. Bấm *Passed* hoặc *Failed* cho bước đó.
4. Bấm *Finish*, rồi *Save report* hoặc *Copy for a ticket*.
- Báo cáo là một trang HTML có các bước, ảnh, request và crash. Mở được bằng mọi trình duyệt.
- Token và mật khẩu đã được ẩn. Dữ liệu khác như tên, số điện thoại trong request thì không. Hãy xem lại trước khi gửi cho người khác.
> session | Mở phiên test

## crashes | Crash và treo app
Khi thiết bị đang bật, Tapline theo dõi app bị crash, bị treo (ANR) hoặc crash trong code native. Một thông báo hiện ra, cùng dòng màu đỏ bên dưới thiết bị.
- Cửa sổ crash có stack trace, đánh dấu các dòng thuộc app của bạn, và những request ngay trước đó.
- *Copy for a ticket* sao chép tất cả.
> crashes | Mở danh sách crash

## conditions | Cài đặt test trên điện thoại
Mở menu ⋮ của thiết bị, hoặc nút *Test*, rồi chọn *Test settings*.
- Giao diện tối, cỡ chữ, hiệu ứng, *Show touches*, *Airplane mode*.
- *End it in the background* làm giống Android khi thiếu bộ nhớ. Mở lại app: màn hình và dữ liệu đang nhập phải còn nguyên.
- *Clear its data* đưa app về như vừa cài mới.
- *Record the screen* lưu video tối đa 3 phút.
*Put everything back* trả điện thoại về như cũ. Đóng Tapline cũng vậy.

## checks | Kiểm tra mọi response
Ghi ra điều gì phải luôn đúng, Tapline sẽ kiểm tra trên mọi thứ app làm.
1. Bấm *code is 0*, *Status below 400*, *Answers within 1 s* hoặc *Another one*.
2. Nhập một phần địa chỉ. Method để *Any method* hoặc chọn một loại.
3. Dùng app như bình thường. Response vi phạm được đánh dấu và tính là lỗi.
- `code là 0` tìm ra lỗi bị giấu sau status 200.
- Gõ `check:failed` vào ô lọc để liệt kê tất cả.
> checks | Mở phần kiểm tra

## playback | Chạy app không cần server
App nhận đúng các response đã ghi, theo đúng thứ tự. Hợp để demo, khi server hỏng, và khi cần test đi test lại trên cùng dữ liệu.
1. Dùng app một lần với server thật để có dữ liệu phát lại.
2. Mở *Test* và chọn *Run the app without its server*, rồi bấm nút màu xanh.
3. Chọn cách xử lý request chưa có trong bản ghi: *Ask the server* hoặc *Fail*.
4. Bấm *Stop playback* khi xong.
- Để giữ bản ghi cho hôm khác, dùng *Export shown requests (HAR)* rồi mở lại ở đây. File có chứa token.
> playback | Mở phần phát lại

## versions | So sánh với phiên bản trước
Cho biết phiên bản mới của app hoặc server đã thay đổi những gì.
1. Dùng phiên bản cũ. Mở *Compare with an earlier recording* và giữ lại những gì trong danh sách.
2. Cài phiên bản mới và làm đúng các bước đó.
3. Cửa sổ liệt kê API mới và API bị thiếu, trường bị mất, nhiều lỗi hơn, trả lời chậm hơn. Mục nghiêm trọng nhất nằm trên cùng.
> versions | So sánh phiên bản

# API client
## api | Tự gửi request
Chuyển sang *API client* ở đầu thanh bên, hoặc nhấn `Cmd+E`.
1. Bấm *New request* và nhập địa chỉ, hoặc dán một lệnh cURL.
2. Điền *Parameters*, *Body*, *Headers* và *Authorization*.
3. Nhấn `Cmd+Enter` để gửi và `Cmd+S` để lưu.
- *From the app* trong *Authorization* dùng đúng thông tin app trên điện thoại đang gửi. Không phải sao chép token; chỉ gửi tới đúng server đó.
- Viết `{{name}}` để dùng biến. `{{$uuid}}` và `{{$timestamp}}` được tạo mới mỗi lần.
- *After response* giữ một giá trị cho request sau, ví dụ token, và kiểm tra response.
- Đánh dấu một môi trường là production thì Tapline sẽ hỏi lại trước khi gửi request có thể thay đổi dữ liệu.
> api | Request mới

## collections | Collection và môi trường
- *From traffic* tạo collection từ những gì app đã gửi: mỗi endpoint một request, id và server được đổi thành biến. Mật khẩu và token được bỏ ra.
- *Import* đọc collection và môi trường của Postman và Hoppscotch, và OpenAPI dạng JSON.
- Menu ⋮ của thư mục có *Run all requests*, *Authorization* cho mọi request bên trong, và *Export for Postman*.
- Đổi môi trường ở góc trên bên phải để gửi cùng các request tới dev, staging hoặc production.
> collection | Tạo collection từ traffic

## toapp | Từ API client sang app
- *Send to the app* đưa cho app response bạn vừa nhận, hoặc một biến thể: rỗng, null, chữ dài, lỗi, bị đăng xuất hoặc chậm. Mở lại màn hình trong app để xem. Bấm *Stop* khi xong.
- Tapline nhớ response trông như thế nào. Khi trường bị mất hoặc đổi kiểu, dòng *Response changed* hiện ra trước khi người dùng của bạn gặp lỗi.
- *Compare with another environment* gửi request tới cả hai môi trường và cho xem khác biệt.

# Chia sẻ và trợ giúp
## share | Báo lỗi, chia sẻ request
- Bấm chuột phải vào request, hoặc dùng *Copy as*, rồi chọn *Copy bug report (Markdown)*. Báo cáo có địa chỉ, thời gian, header, body hai chiều và lệnh cURL, đã ẩn token và mật khẩu.
- *Copy as cURL* và *Copy as OkHttp (Kotlin)* có token thật để lệnh chạy được. Đừng dán ở nơi công khai.
- *Copy response as Kotlin data class* và *Copy response as TypeScript* viết sẵn kiểu dữ liệu cho bạn.
- *Export shown requests (HAR)* lưu danh sách để mở bằng Tapline, Chrome hoặc Charles. File có cookie và token.

## ai | Claude và các trợ lý AI khác
Claude Code, Cursor và các công cụ khác có thể đọc request, tìm lỗi và thêm quy tắc. Mục này tắt cho tới khi bạn bật. Chỉ khi đó trợ lý của bạn mới dùng token của nó.
1. Mở *Settings* và bật *Let assistants on this computer read captured traffic*.
2. Bấm *Copy command for Claude Code* rồi chạy một lần trong terminal.
3. Hỏi, ví dụ: "Vì sao màn hình danh sách không có dữ liệu?"
- *Hide tokens and passwords* đang bật sẵn. Dữ liệu khác trong body thì trợ lý AI vẫn đọc được.
- Trợ lý AI không bao giờ thay đổi dữ liệu trên production.
> settings | Mở cài đặt

## trouble | Khi không chạy như ý
### Danh sách trống
- Công tắc của thiết bị đã bật chưa, và góc trên bên trái có hiện *Recording* không?
- Xóa bộ lọc, xem lại các host và tab. Có thể request đang bị ẩn.
- Đã chọn riêng một app bên dưới thiết bị? Khi đó app khác không hiện.
- Client của app có thể bỏ qua proxy (`Proxy.NO_PROXY`, hoặc Flutter cho tới khi đặt `findProxy`).
### App mất mạng, hoặc hiện hình ổ khóa
- App không tin chứng chỉ. Đọc mục "Đọc HTTPS trên Android", rồi bấm *Try again*.
- Sau khi cài chứng chỉ, khởi động lại app.
- Tắt rồi bật lại công tắc của thiết bị.
### Không thấy điện thoại
- Dùng cáp: có hiện *Allow USB debugging on the phone* không? Hãy nhìn màn hình điện thoại.
- Wi-Fi: hai máy cùng mạng, Wireless debugging đang bật, và Tapline được cho phép trong **System Settings > Privacy & Security > Local Network** trên Mac. Mạng khách và VPN thường chặn việc này.
- Với Xiaomi, Oppo và Vivo, bật thêm **USB debugging (Security settings)**.
### Trình duyệt báo lỗi chứng chỉ
Khởi động lại trình duyệt một lần sau khi thêm chứng chỉ. Các tab sẽ mở lại.
> settings | Mở cài đặt

## update | Cập nhật, log, gỡ Tapline
Số phiên bản nằm ở góc dưới bên phải. Khi có bản mới, nó đổi thành nút bấm.
1. Bấm vào đó. Cửa sổ hiện phiên bản đang dùng, phiên bản mới nhất và mọi thay đổi ở giữa.
2. Bấm *Update and restart*. Tapline tải bản mới, cài đặt rồi tự mở lại.
- Khởi động lại sẽ xóa danh sách và tắt các thiết bị. Hãy xuất trước những request cần giữ. Khi phiên test đang chạy, Tapline chờ tới khi phiên kết thúc hoặc bạn bấm *Restart now*.
- Cập nhật xong, chính cửa sổ này cho biết có gì mới.
- *Look for updates* để kiểm tra ngay. Tapline cũng tự kiểm tra lúc mở và mỗi sáu giờ.
- *Save log* trong *About Tapline* lưu một file ghi lại những gì Tapline đã làm. Gửi kèm file này khi có lỗi. Trong đó không có request, token hay mật khẩu.
- *Remove Tapline from this computer* trong *About Tapline* xóa app, cài đặt và chứng chỉ. Điện thoại được trả về cài đặt cũ trước.
> update | Mở Cập nhật

## keys | Phím tắt
- `Cmd+P` mọi lệnh: gõ điều bạn muốn làm
- `Cmd+F` tìm trong response, hoặc chuyển tới ô lọc
- `Cmd+Shift+F` chuyển tới ô lọc
- `Cmd+K` xóa danh sách, trừ request đã ghim
- `Cmd+R` gửi lại request đang chọn
- `Cmd+E` chuyển giữa traffic và API client
- `Cmd+N` request mới
- `Cmd+1` tới `Cmd+9` các tab thiết bị
- `Cmd+Up` và `Cmd+Down` request đầu tiên và mới nhất
- `Up`, `Down` và `Esc` di chuyển trong danh sách, đóng khung chi tiết
- `Cmd+Enter`, `Cmd+S` và `Cmd+W` gửi, lưu và đóng request trong API client
- `Cmd+,` cài đặt
- `F1` mục hướng dẫn này
