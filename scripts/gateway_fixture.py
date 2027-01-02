def gateway_response(connection, method, path, headers, body):
    try:
        connection.request(method, path, headers=headers, body=body)
    except BrokenPipeError:
        # The Gateway can reject the headers before http.client writes the body.
        if not body:
            raise
        response = connection.getresponse()
        if not 400 <= response.status < 500:
            response.close()
            raise
        return response
    return connection.getresponse()
